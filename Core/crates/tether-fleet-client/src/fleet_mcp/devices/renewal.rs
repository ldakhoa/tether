//! A verification that starts each of its two replays on a new device: another disposable one of
//! the same pool is booked, started and given the build, and only then takes the place of the held
//! one, which its Mac deletes. When any of that fails, the held device stays as it was.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tether_hub_link::agent::{
    self, DEVICE_STOPPED, Reply, Request, SERVICE_TIER_UNAVAILABLE, START_STORAGE_FAILURE,
};
use tether_hub_link::capacity;
use tether_hub_link::dial::Dialer;
use tokio::runtime::Handle;
use tokio::time::{Instant, timeout};
use tokio_util::sync::CancellationToken;

use super::{CANCELLED, Connection, LOST};
use crate::caller::Run;
use crate::fresh::{self, Asked, Fresh, Original};
use crate::http_client::HttpClient;
use crate::spec::FleetDeviceAccess;

pub(super) const NOT_OFFERED: &str = "reset device is not offered here: the server needs --allow-installs and --allow-clear-state, virtual devices, and no --share-live, because people would watch the device that is let go. Nothing was reset.";
pub(super) const ADOPTED: &str = "This server does not know the original selection for this booking. The device stays held. Use the app reset, or connect with match for a device reset.";
const ATTACH_FAILED: &str = "The new device did not answer.";
const START_FAILED: &str = "The new device did not start. Its Mac may have no room for it.";
const INSTALL_FAILED: &str = "The build was not installed on the new device. Check Mac approval.";
const UNPROVEN: &str = "The Mac could not confirm the installed build on the new device.";

/// How long the hub and the Mac have to hand over a device that is booked.
const ATTACH: Duration = Duration::from_secs(25);
/// How long a new device may wait until its Mac has room to start it.
const ROOM: Duration = Duration::from_secs(120);
const INSTALL: Duration = Duration::from_secs(325);

/// Whether a server started with `access` can put a new device in the place of the held one.
pub(super) fn offered(access: &FleetDeviceAccess) -> bool {
    access.installs && access.clear_state && !access.physical && !access.share_live
}

pub(super) struct Renewal {
    client: Arc<HttpClient>,
    dialer: Dialer,
    token: String,
    asked: Asked,
}

impl Renewal {
    pub(super) fn new(
        client: Arc<HttpClient>,
        dialer: Dialer,
        token: String,
        wait: Duration,
        run: Option<Run>,
        original: Arc<Original>,
    ) -> Self {
        let asked = Asked {
            metadata: original.metadata.clone(),
            wait,
            run,
            ..Asked::default()
        };
        Self {
            client,
            dialer,
            token,
            asked,
        }
    }

    /// Runs on a thread that may block.
    pub(super) fn renew(
        &self,
        runtime: &Handle,
        held: &RefCell<Box<Connection>>,
        build: i64,
        app: &str,
        cancel: &CancellationToken,
        on_handover: impl FnOnce(),
    ) -> Result<(), String> {
        // One Renewal serves both replays. The first handover can resolve a
        // baseline name to a version, so read the selection from the current hold.
        let (id, typing, original, asked) = {
            let held = held.borrow();
            let original = held.original.clone().ok_or(ADOPTED)?;
            let asked = Asked {
                original: Some(original.clone()),
                held_revision: held.revision.clone(),
                tier: held.tier.clone(),
                keep_nothing: held.keep_nothing,
                ..self.asked.clone()
            };
            (held.id.clone(), held.typing.clone(), original, asked)
        };
        let fresh = fresh::reserve(&self.client, &id, &asked, cancel)
            .map_err(|problem| problem.message().to_owned())?;
        let next = runtime.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(CANCELLED),
                result = self.ready(&fresh, &asked, build, app) => result,
            }
        });
        let mut next = match next {
            Ok(next) => next,
            Err(reason) => {
                fresh::cancel_booking(&self.client, &fresh.booking);
                return Err(format!("{reason} The device you hold stays held."));
            }
        };
        next.typing = typing;
        next.tier = asked.tier;
        next.keep_nothing = asked.keep_nothing;
        next.original = Some(original.on_replacement(&fresh.row));
        next.booking = Some(fresh.booking);
        let mut old = held.replace(Box::new(next));
        on_handover();
        let disconnect = request("disconnect_device", json!({}));
        // Its Mac deletes the old device whether it answers in time or not: the connection ends.
        let _ = runtime
            .block_on(async { timeout(Duration::from_secs(5), old.request(&disconnect)).await });
        Ok(())
    }

    /// Attaches the booked device, starts it when needed, and installs the build with approval.
    async fn ready(
        &self,
        fresh: &Fresh,
        asked: &Asked,
        build: i64,
        app: &str,
    ) -> Result<Connection, &'static str> {
        let open = Connection::open_booking(
            &self.dialer,
            &self.token,
            &fresh.booking,
            &fresh.id,
            &fresh.revision,
        );
        let mut next = (timeout(ATTACH, open).await)
            .map_err(|_| ATTACH_FAILED)?
            .map_err(|_| ATTACH_FAILED)?;
        if fresh.row["state"] != "booted" || asked.tier.is_some() {
            let mut boot = request("boot_device", json!({"admission": "immediate"}));
            if let Some(tier) = &asked.tier {
                boot.arguments.insert("serviceTier".into(), json!(tier));
            }
            let seconds = fresh.row["startSeconds"].as_u64();
            let limit = boot.boot_client_limit(seconds.unwrap_or(capacity::START_SECONDS));
            let until = Instant::now() + ROOM;
            loop {
                match answer(&mut next, &boot, limit).await? {
                    Reply::Done { .. } => break,
                    // The Mac started nothing: it has no room now.
                    Reply::Waiting { .. } if Instant::now() < until => {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    Reply::Failed { message } => {
                        return Err([START_STORAGE_FAILURE, SERVICE_TIER_UNAVAILABLE]
                            .into_iter()
                            .find(|known| message == *known)
                            .unwrap_or(START_FAILED));
                    }
                    _ => return Err(START_FAILED),
                }
            }
        }
        let install = request("install_app", json!({"buildId": build}));
        match answer(&mut next, &install, INSTALL).await? {
            Reply::Done { .. } => {}
            Reply::Failed { message } => {
                return Err([
                    agent::INSTALL_NEEDS_APPROVAL,
                    agent::INSTALL_DECLINED,
                    agent::INSUFFICIENT_DISK,
                ]
                .into_iter()
                .find(|known| message == *known)
                .unwrap_or(INSTALL_FAILED));
            }
            _ => return Err(INSTALL_FAILED),
        }
        let proof = Request::check_installation(build, app);
        match answer(&mut next, &proof, ATTACH).await? {
            Reply::Done { text } if text == "build-ready" => Ok(next),
            _ => Err(UNPROVEN),
        }
    }
}

async fn answer(
    device: &mut Connection,
    request: &Request,
    limit: Duration,
) -> Result<Reply, &'static str> {
    match timeout(limit, device.request(request)).await {
        Ok(Ok(Reply::Failed { message })) if message == DEVICE_STOPPED => Err(DEVICE_STOPPED),
        Ok(Ok(reply)) => Ok(reply),
        _ => Err(LOST),
    }
}

fn request(tool: &str, arguments: serde_json::Value) -> Request {
    Request {
        tool: tool.into(),
        arguments: serde_json::from_value(arguments).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult};
    use serde_json::Value;
    use tether_hub_link::WsByteStream;
    use tether_hub_link::agent::{
        CAPTURE_READY, MAX_REPLY, MAX_REQUEST, PREPARE_CAPTURE, receive, send,
    };
    use tether_hub_link::lease;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_util::compat::TokioAsyncReadCompatExt;

    use super::super::{Devices, tools};
    use super::*;
    use crate::fleet_mcp::Fleet;

    fn access() -> FleetDeviceAccess {
        FleetDeviceAccess {
            installs: true,
            clear_state: true,
            ports: true,
            ..FleetDeviceAccess::default()
        }
    }

    #[test]
    fn a_device_reset_is_offered_only_where_the_new_device_can_be_prepared() {
        for (access, offers) in [
            (access(), true),
            (
                FleetDeviceAccess {
                    installs: false,
                    ..access()
                },
                false,
            ),
            (
                FleetDeviceAccess {
                    physical: true,
                    ..access()
                },
                false,
            ),
            (
                FleetDeviceAccess {
                    share_live: true,
                    ..access()
                },
                false,
            ),
        ] {
            assert_eq!(offered(&access), offers);
            let tools = tools(false, access);
            let verify = tools.iter().find(|tool| tool.name == "capture_flow");
            let fields = &verify.unwrap().input_schema["properties"];
            for field in ["reset", "waitSeconds"] {
                assert_eq!(fields.get(field).is_some(), offers, "{field}");
            }
        }
    }

    enum Interruption {
        Disconnect,
        Cancel(CancellationToken),
    }

    /// A hub with disposable devices `a`, `b` and `c`.
    #[derive(Default)]
    struct Hub {
        log: Mutex<Vec<String>>,
        /// The Mac declines the build on this one.
        declines: &'static str,
        bookings: Mutex<Vec<Value>>,
        android: bool,
        default_baseline: Option<&'static str>,
        baseline_id: Option<Value>,
        interrupt_check: Mutex<Option<Interruption>>,
        /// The ID or labels that change while a device is held.
        changed: &'static str,
    }

    impl Hub {
        fn note(&self, letter: &str, tool: &str) {
            self.log.lock().unwrap().push(format!("{letter}:{tool}"));
        }

        fn row(&self, letter: &str) -> Value {
            let held = format!("{letter}:hold");
            let busy = {
                let log = self.log.lock().unwrap();
                if self.changed == "return" && letter == "a" {
                    log.iter()
                        .rev()
                        .find(|step| matches!(step.as_str(), "a:hold" | "a:disconnect_device"))
                        == Some(&held)
                } else {
                    log.contains(&held)
                }
            };
            if !self.android {
                return json!({"sessionId": letter.repeat(43), "revision": letter.repeat(43), "kind": "simulator",
                    "platform": "iOS", "osVersion": "26.5", "state": "booted",
                    "capabilities": ["single_use"], "busy": busy});
            }
            let mut row = json!({"sessionId": letter.repeat(43), "revision": letter.repeat(43),
                "kind": "emulator", "platform": "android", "model": "Pixel 9", "osVersion": "16",
                "state": "booted", "busy": busy, "workerImage": "android-36.google_apis.arm64-v8a",
                "serviceTiers": ["lean"], "capabilities": ["touch","single_use"],
                "pools": ["shared", "nightly"], "tags": ["ci"], "keepsNothing": true,
                "declared": {"device_location": "eu"},
                "traits":{"form":"phone","gpu":"hardware","retention":"discarded"}});
            if self.baseline_id.is_some() || matches!(self.changed, "baseline" | "newer-baseline") {
                // Once b is held, both b and the free device can report a newer
                // version without a revision change. They still look alike.
                let newer = match self.changed {
                    "newer-after-grant" => self.log.lock().unwrap().iter().any(|s| s == "a:hold"),
                    "newer-baseline" if letter != "a" => {
                        self.log.lock().unwrap().iter().any(|s| s == "b:hold")
                    }
                    _ => false,
                };
                row["traits"]["modelKey"] = json!("google/pixel-9");
                row["baseline"] = json!({"name":"shop", "version": if newer { 2 } else { 1 },
                    "kind":"recipe", "platform":"android", "digest":"a".repeat(64)});
            }
            if letter == "b" && self.bookings.lock().unwrap().len() >= 2 {
                match self.changed {
                    "tag" => row["tags"] = json!(["other"]),
                    "pool" => row["pools"] = json!(["shared"]),
                    "form" => row["declared"]["form"] = json!("tablet"),
                    "abi" => row["traits"]["abi"] = json!(["x86_64"]),
                    "gpu" => row["declared"]["gpu"] = json!("software"),
                    "location" => row["declared"]["device_location"] = json!("us"),
                    "unknown" => row["declared"]["device_location"] = Value::Null,
                    "kept" => row["traits"]["retention"] = json!("kept"),
                    "unconfirmed" => row["keepsNothing"] = Value::Null,
                    "tier" => row["serviceTiers"] = json!(["stock"]),
                    "revision" => row["revision"] = json!("z".repeat(43)),
                    "touch" => row["capabilities"] = json!(["single_use"]),
                    _ => {}
                }
            }
            row
        }

        async fn serve(&self, mut socket: TcpStream) {
            let mut buffer = [0; 8192];
            let header = loop {
                let size = socket.peek(&mut buffer).await.unwrap();
                assert!(size > 0 && size < buffer.len());
                let end = buffer[..size]
                    .windows(4)
                    .position(|part| part == b"\r\n\r\n");
                if let Some(end) = end {
                    break String::from_utf8(buffer[..end + 4].to_vec()).unwrap();
                }
                tokio::task::yield_now().await;
            };
            let path = header.split_whitespace().nth(1).unwrap();
            if path == lease::CHANNEL_PATH {
                // A real client forward to a synthetic echo service. Keep the
                // server open independently of the device connection.
                let socket = tokio_tungstenite::accept_async(socket).await.unwrap();
                let mut streams = tokio::task::JoinSet::new();
                lease::mux::accept(WsByteStream::new(socket).compat(), |mut stream| {
                    streams.spawn(async move {
                        let head = lease::data::receive_head(&mut stream, Duration::from_secs(5))
                            .await
                            .unwrap();
                        let ok = lease::Answer::code(lease::Code::Ok);
                        lease::data::send_head(&mut stream, &ok).await.unwrap();
                        match head {
                            lease::Head::Forward { port: 8081 } => {
                                let _ = stream.read_u8().await;
                            }
                            lease::Head::Connect { port: 8081 } => {
                                let (mut read, mut write) = tokio::io::split(stream);
                                let _ = tokio::io::copy(&mut read, &mut write).await;
                            }
                            _ => panic!("unexpected lease operation"),
                        }
                    });
                })
                .await;
                return;
            }
            let device = (path.strip_prefix("/api/v1/devices/"))
                .or_else(|| path.split_once("/attach?sessionId=").map(|(_, id)| id));
            if let Some(id) = device {
                return self.device(socket, &id[..1]).await;
            }
            let length = (header.to_ascii_lowercase().lines())
                .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
                .unwrap_or(0);
            let mut request = vec![0; header.len() + length];
            socket.read_exact(&mut request).await.unwrap();
            self.note("http", "request");
            let rows = ["a", "b", "c"].map(|letter| self.row(letter));
            let (status, answer) = match path {
                "/api/v1/token" => (
                    200,
                    json!({"kind": "device", "scope": "control", "hub": {"features": [
                        "booking-match", "booking-retention", "booking-image-tag", "booking-borrow"
                    ]}}),
                ),
                "/api/v1/devices"
                    if self.changed == "unavailable"
                        && self.bookings.lock().unwrap().len() == 2
                        && !self.steps().iter().any(|step| step == "booking:cancel") =>
                {
                    (
                        409,
                        json!({"code":"device_busy","error":"The device is busy.","retryable":true}),
                    )
                }
                "/api/v1/devices" => {
                    let mut items = Vec::from(rows);
                    match self.changed {
                        "missing" => items[0]["revision"] = Value::Null,
                        "changed" => items[0]["revision"] = json!("d".repeat(43)),
                        "duplicate" => items.push(items[0].clone()),
                        "duplicate-reserved" if self.bookings.lock().unwrap().len() >= 2 => {
                            items.push(items[1].clone());
                        }
                        "second" if items[1]["busy"] == true => {
                            items[1]["revision"] = json!("d".repeat(43));
                        }
                        _ => {}
                    }
                    (200, json!({ "items": items }))
                }
                _ if path.ends_with("/cancel") => {
                    self.note("booking", "cancel");
                    (200, json!({"status": "cancelled"}))
                }
                _ => {
                    assert!(path.starts_with("/api/v1/bookings/"), "{path}");
                    let mut free = rows.iter().find(|row| row["busy"] == false).unwrap();
                    let mut receipt = json!({"status":"reserved"});
                    if let Some(id) = &self.baseline_id {
                        receipt["device"] = json!({"baselineId":id});
                        // Saving a device is separate from the baseline it started from.
                        receipt["baseline"] = json!({"state":"saved","id":"other@9"});
                    }
                    if length > 0 {
                        let selection: Value =
                            serde_json::from_slice(&request[header.len()..]).unwrap();
                        receipt["serviceTier"] = json!({"asked":selection["serviceTier"]});
                        receipt["retention"] = selection["retention"].clone();
                        self.bookings.lock().unwrap().push(selection);
                        if self.bookings.lock().unwrap().len() >= 2 {
                            match self.changed {
                                "service-receipt" => {
                                    receipt["serviceTier"]["asked"] = json!({"name":"stock"})
                                }
                                "retention-receipt" => receipt["retention"] = Value::Null,
                                "baseline-receipt" => {
                                    receipt["device"]["baselineId"] = json!("shop@2")
                                }
                                _ => {}
                            }
                        }
                        if self.changed == "same" {
                            free = &rows[0];
                        }
                    }
                    if receipt["device"].is_object() && self.changed != "missing-kind" {
                        receipt["device"]["kind"] = free["kind"].clone();
                    }
                    receipt["sessionId"] = free["sessionId"].clone();
                    receipt["revision"] = free["revision"].clone();
                    (200, receipt)
                }
            };
            let body = answer.to_string();
            let head = format!(
                "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all((head + &body).as_bytes()).await.unwrap();
        }

        async fn device(&self, socket: TcpStream, letter: &str) {
            let socket = tokio_tungstenite::accept_async(socket).await.unwrap();
            let mut stream = WsByteStream::new(socket);
            self.note(letter, "hold");
            send(&mut stream, &Reply::Ready, MAX_REPLY).await.unwrap();
            while let Ok(request) = receive::<Request>(&mut stream, MAX_REQUEST).await {
                let tool = request.tool.as_str();
                self.note(letter, tool);
                let text = |text: &str| Reply::Done { text: text.into() };
                let reply = match tool {
                    lease::TOOL => {
                        text(&json!({"key":"k".repeat(43),"allow":["ports"]}).to_string())
                    }
                    "resolve_flow_build" => text("com.example.Notes"),
                    "check_flow" => {
                        let interruption = self.interrupt_check.lock().unwrap().take();
                        match interruption {
                            Some(Interruption::Disconnect) => return,
                            Some(Interruption::Cancel(token)) => {
                                token.cancel();
                                let _ = stream.read_u8().await;
                                return;
                            }
                            None => text("build-ready"),
                        }
                    }
                    PREPARE_CAPTURE => text(CAPTURE_READY),
                    "query_ui_tree" => {
                        text(r#"{"screen":{"width":400,"height":800},"elements":[]}"#)
                    }
                    "install_app" if letter == self.declines => Reply::Failed {
                        message: agent::INSTALL_DECLINED.into(),
                    },
                    "disconnect_device" => Reply::Released,
                    _ => text("Done"),
                };
                send(&mut stream, &reply, MAX_REPLY).await.unwrap();
                if request.disconnect() {
                    return;
                }
            }
        }

        /// The holds, installs, clears and releases, in order.
        fn steps(&self) -> Vec<String> {
            let shown = [
                "hold",
                "install_app",
                "clear_app_data",
                "disconnect_device",
                "cancel",
            ];
            (self.log.lock().unwrap().iter())
                .filter(|step| shown.iter().any(|name| step.ends_with(&format!(":{name}"))))
                .cloned()
                .collect()
        }
    }

    /// Holds device `a`, records a launch and a key, and hands over to `work`.
    fn with_draft(hub: Hub, work: impl AsyncFnOnce(&Devices, &Hub)) {
        let a = "a".repeat(43);
        with_selection(hub, json!({"sessionId":a,"revision":a}), work);
    }

    fn with_selection(hub: Hub, connect: Value, work: impl AsyncFnOnce(&Devices, &Hub)) {
        with_connect(hub, connect, async move |devices, hub, answer| {
            assert_ne!(answer.is_error, Some(true), "{answer:?}");
            assert_eq!(data(&answer)["sessionId"], "a".repeat(43));
            for (tool, arguments) in [
                ("launch_app", json!({"buildId": 7})),
                ("press_key", json!({"key": "enter"})),
            ] {
                let answer = call(devices, tool, "a", arguments).await;
                assert_ne!(answer.is_error, Some(true), "{tool}: {answer:?}");
            }
            work(devices, hub).await;
        });
    }

    fn with_connect(
        hub: Hub,
        mut connect: Value,
        work: impl AsyncFnOnce(&Devices, &Hub, CallToolResult),
    ) {
        // The client for bookings has a runtime of its own, which must not end inside another one.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = Arc::new(HttpClient::hub(&origin, "--hub", Some("test")).unwrap());
        let devices = Arc::new(
            Devices::new(&origin, "test", false, access())
                .unwrap()
                .with_booking(client.clone(), None),
        );
        let fleet = Fleet {
            build_project: None,
            client,
            devices: Some(devices.clone()),
            permits: Arc::new(tokio::sync::Semaphore::new(2)),
            screenshots: false,
            connecting: Default::default(),
            standing: Default::default(),
            save_flows: false,
            physical: false,
            agent: crate::caller::shared(None),
            suffix: "test".into(),
            run: None,
            baseline: hub.default_baseline.map(str::to_owned),
        };
        let hub = Arc::new(Hub {
            android: connect["match"].is_object(),
            ..hub
        });
        let server = hub.clone();
        runtime.spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let server = server.clone();
                tokio::spawn(async move { server.serve(socket).await });
            }
        });
        let limit = Duration::from_secs(60);
        let test = async {
            connect["capture"] = json!(true);
            let request = CallToolRequestParams::new("connect_device")
                .with_arguments(connect.as_object().unwrap().clone());
            let CallToolResponse::Complete(answer) = fleet
                .execute(request, CancellationToken::new())
                .await
                .unwrap()
            else {
                panic!("connect_device did not finish");
            };
            work(&devices, &hub, answer).await;
        };
        runtime
            .block_on(async { timeout(limit, test).await })
            .unwrap();
    }

    async fn call(
        devices: &Devices,
        tool: &str,
        letter: &str,
        mut arguments: Value,
    ) -> CallToolResult {
        arguments["sessionId"] = json!(letter.repeat(43));
        let arguments = arguments.as_object().unwrap().clone();
        let cancel = CancellationToken::new();
        devices.call(tool, arguments, &cancel).await.unwrap()
    }

    fn data(answer: &CallToolResult) -> Value {
        serde_json::from_str(json!(answer)["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn selected() -> Value {
        json!({"match":{"pool":"nightly","form":"phone","imageTag":"google_apis",
            "capabilities":"touch","require":"tag=ci,gpu=hardware,device_location=eu,abi=arm64-v8a"},
            "metadata":{"purpose":"ci"},"serviceTier":{"name":"lean","keep":["youtube"]},"retention":"none"})
    }

    #[test]
    fn both_replays_keep_the_requested_pool_labels_and_services() {
        let mut short = selected();
        short["device"] = json!("Pixel 9");
        short["os"] = json!("16");
        short["match"]["create"] = json!(false);
        for connect in [selected(), short] {
            with_selection(Hub::default(), connect, async |devices, hub| {
                let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                let result = data(&result);
                assert_eq!(result["verified"], true, "{result}");
                assert_eq!(result["sessionId"], "c".repeat(43));
                let bookings = hub.bookings.lock().unwrap();
                assert_eq!(bookings.len(), 3);
                for booking in &bookings[1..] {
                    let wanted = &booking["match"];
                    assert_eq!(wanted["pool"], "nightly");
                    assert_eq!(wanted["form"], "phone");
                    assert_eq!(wanted["imageTag"], "google_apis");
                    assert_eq!(
                        wanted["require"],
                        "tag=ci,gpu=hardware,device_location=eu,abi=arm64-v8a"
                    );
                    assert_eq!(wanted["capabilities"], "touch,single_use");
                    assert_eq!(wanted["model"], "Pixel 9");
                    assert_eq!(wanted["osVersion"], "16");
                    for field in ["create", "allowDownload", "device", "os"] {
                        assert!(wanted.get(field).is_none());
                    }
                    assert_eq!(booking["retention"], "none");
                    assert_eq!(booking["serviceTier"]["name"], "lean");
                    assert_eq!(booking["serviceTier"]["keep"], json!(["youtube"]));
                    assert_eq!(booking["metadata"], json!({"purpose":"ci"}));
                }
            });
        }
    }

    #[test]
    fn changed_labels_or_a_repeated_id_cancel_only_the_new_reservation() {
        for changed in [
            "tag",
            "pool",
            "form",
            "touch",
            "same",
            "gpu",
            "abi",
            "location",
            "unknown",
            "kept",
            "unconfirmed",
            "tier",
            "revision",
            "duplicate-reserved",
            "service-receipt",
            "retention-receipt",
            "unavailable",
        ] {
            let hub = Hub {
                changed,
                ..Hub::default()
            };
            with_selection(hub, selected(), async |devices, hub| {
                let result = call(
                    devices,
                    "capture_flow",
                    "a",
                    json!({"reset":"device","waitSeconds":1}),
                )
                .await;
                let result = data(&result);
                assert_eq!(result["verified"], false, "{changed}: {result}");
                assert_eq!(result["sessionId"], "a".repeat(43));
                assert_eq!(hub.bookings.lock().unwrap().len(), 2);
                assert_eq!(hub.steps(), ["a:hold", "booking:cancel"]);
                let release = call(devices, "disconnect_device", "a", json!({})).await;
                assert_ne!(release.is_error, Some(true));
            });
        }
    }

    #[test]
    fn a_refused_reset_keeps_the_port_but_a_new_hold_of_the_same_session_drops_it() {
        for changed in ["newer-after-grant", "return"] {
            let hub = Hub {
                changed,
                baseline_id: Some(json!("shop@1")),
                ..Hub::default()
            };
            let connect = json!({"match":{"baseline":"shop"}});
            with_selection(hub, connect, async |devices, hub| {
                let port = open_forward(devices).await;
                let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                let result = data(&result);
                assert_eq!(result["verified"], changed == "return", "{result}");
                assert_eq!(result["sessionId"], "a".repeat(43));
                let listed =
                    data(&call(devices, "device_ports", "a", json!({"action":"list"})).await);
                if changed == "return" {
                    assert_eq!(hub.bookings.lock().unwrap().len(), 3);
                    assert_eq!(listed["rules"], json!([]));
                    closed(port).await;
                } else {
                    assert_eq!(hub.steps(), ["a:hold"]);
                    assert_eq!(listed["rules"][0]["localPort"], port);
                    echo(port).await;
                }
                let release = call(devices, "disconnect_device", "a", json!({})).await;
                assert_ne!(release.is_error, Some(true));
                closed(port).await;
            });
        }
    }

    async fn open_forward(devices: &Devices) -> u16 {
        let args = json!({"action":"forward","devicePort":8081});
        let result = call(devices, "device_ports", "a", args).await;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        let port = u16::try_from(data(&result)["rule"]["localPort"].as_u64().unwrap()).unwrap();
        echo(port).await;
        port
    }

    async fn echo(port: u16) {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        socket.write_u8(42).await.unwrap();
        assert_eq!(socket.read_u8().await.unwrap(), 42);
    }

    async fn closed(port: u16) {
        timeout(Duration::from_secs(5), async {
            while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the old listener closes");
    }

    #[test]
    fn a_lost_or_cancelled_replay_retires_the_held_port() {
        for cancel_replay in [false, true] {
            with_draft(Hub::default(), async |devices, hub| {
                let port = open_forward(devices).await;
                let cancel = CancellationToken::new();
                // Recording the launch also checks the installation. Interrupt only
                // the verification that follows a successful launch and port forward.
                *hub.interrupt_check.lock().unwrap() = Some(if cancel_replay {
                    Interruption::Cancel(cancel.clone())
                } else {
                    Interruption::Disconnect
                });
                let args = json!({"sessionId":"a".repeat(43)});
                let answer = devices
                    .call("capture_flow", args.as_object().unwrap().clone(), &cancel)
                    .await
                    .unwrap();
                assert!(hub.interrupt_check.lock().unwrap().is_none());
                assert_eq!(cancel.is_cancelled(), cancel_replay);
                assert!(answer.is_error == Some(true) || data(&answer)["verified"] == false);
                assert!(!devices.connected().await);
                closed(port).await;
                assert_eq!(hub.steps(), ["a:hold"]);
            });
        }
    }

    #[test]
    fn the_granted_baseline_pins_the_first_replay_including_the_server_default() {
        for (given, changed) in [
            (Some("shop"), ""),
            (Some("shop@1"), ""),
            (Some("shop"), "newer-after-grant"),
            (None, "newer-after-grant"),
        ] {
            let hub = Hub {
                changed,
                default_baseline: Some("shop"),
                baseline_id: Some(json!("shop@1")),
                ..Hub::default()
            };
            let mut connect = json!({"match":{"model":"google/pixel-9"}});
            if let Some(baseline) = given {
                connect["match"]["baseline"] = json!(baseline);
            }
            with_selection(hub, connect, async |devices, hub| {
                let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                let result = data(&result);
                let success = changed.is_empty();
                let current = if success { "c" } else { "a" };
                assert_eq!(result["verified"], success, "{given:?}: {result}");
                assert_eq!(result["sessionId"], current.repeat(43));
                {
                    let bookings = hub.bookings.lock().unwrap();
                    assert_eq!(bookings.len(), if success { 3 } else { 1 });
                    assert_eq!(bookings[0]["match"]["baseline"], given.unwrap_or("shop"));
                    for booking in &bookings[1..] {
                        assert_eq!(booking["match"]["baseline"], "shop@1");
                        assert_eq!(booking["match"]["model"], "google/pixel-9");
                    }
                }
                if !success {
                    assert_eq!(hub.steps(), ["a:hold"]);
                }
                let release = call(devices, "disconnect_device", current, json!({})).await;
                assert_ne!(release.is_error, Some(true));
            });
        }
    }

    #[test]
    fn a_baseline_alone_cannot_confirm_the_kind_of_an_adopted_device() {
        let hub = Hub {
            baseline_id: Some(json!("shop@1")),
            changed: "missing-kind",
            ..Hub::default()
        };
        let connect = json!({"bookingId":crate::library::booking_id()});
        with_connect(hub, connect, async |_, hub, answer| {
            assert_eq!(answer.is_error, Some(true), "{answer:?}");
            assert_eq!(answer.structured_content.unwrap()["code"], "hub_too_old");
            assert!(hub.bookings.lock().unwrap().is_empty());
            assert!(hub.steps().is_empty());
        });
    }

    #[test]
    fn a_bad_granted_baseline_refuses_attach_and_cancels_only_our_booking() {
        for (wanted, id) in [
            (Some("shop"), json!("other@1")),
            (Some("shop@1"), json!("shop@2")),
            (Some("shop"), json!("shop")),
            (Some("shop"), json!("shop@01")),
            (Some("shop"), Value::Null),
            (None, json!(42)),
        ] {
            let hub = Hub {
                baseline_id: Some(id),
                ..Hub::default()
            };
            let connect = match wanted {
                Some(baseline) => json!({"match":{"baseline":baseline}}),
                None => json!({"bookingId":crate::library::booking_id()}),
            };
            with_connect(hub, connect, async |_, hub, answer| {
                assert_eq!(answer.is_error, Some(true), "{answer:?}");
                assert_eq!(answer.structured_content.unwrap()["code"], "changed");
                if wanted.is_some() {
                    assert_eq!(hub.bookings.lock().unwrap().len(), 1);
                    assert_eq!(hub.steps(), ["booking:cancel"]);
                } else {
                    assert!(hub.bookings.lock().unwrap().is_empty());
                    assert!(hub.steps().is_empty());
                }
            });
        }
    }

    #[test]
    fn a_conflicting_granted_baseline_on_replacement_keeps_the_first_hold() {
        let hub = Hub {
            changed: "baseline-receipt",
            baseline_id: Some(json!("shop@1")),
            ..Hub::default()
        };
        with_selection(
            hub,
            json!({"match":{"baseline":"shop"}}),
            async |devices, hub| {
                let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                let result = data(&result);
                assert_eq!(result["verified"], false, "{result}");
                assert_eq!(result["sessionId"], "a".repeat(43));
                assert_eq!(hub.bookings.lock().unwrap().len(), 2);
                assert_eq!(hub.steps(), ["a:hold", "booking:cancel"]);
                let release = call(devices, "disconnect_device", "a", json!({})).await;
                assert_ne!(release.is_error, Some(true));
            },
        );
    }

    #[test]
    fn both_replays_keep_the_confirmed_baseline_version_and_model_key() {
        for changed in ["baseline", "newer-baseline"] {
            let hub = Hub {
                changed,
                ..Hub::default()
            };
            let connect = json!({"match":{"model":"google/pixel-9","baseline":"shop"}});
            with_selection(hub, connect, async |devices, hub| {
                let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                let result = data(&result);
                let verified = changed == "baseline";
                let current = if verified { "c" } else { "b" };
                assert_eq!(result["verified"], verified, "{changed}: {result}");
                assert_eq!(result["sessionId"], current.repeat(43));
                {
                    let bookings = hub.bookings.lock().unwrap();
                    assert_eq!(bookings.len(), if verified { 3 } else { 2 });
                    assert_eq!(bookings[0]["match"]["baseline"], "shop");
                    for booking in &bookings[1..] {
                        assert_eq!(booking["match"]["baseline"], "shop@1");
                        assert_eq!(booking["match"]["model"], "google/pixel-9");
                    }
                }
                if !verified {
                    assert_eq!(
                        hub.steps(),
                        [
                            "a:hold",
                            "b:hold",
                            "b:install_app",
                            "a:disconnect_device",
                            "b:clear_app_data"
                        ]
                    );
                }
                let release = call(devices, "disconnect_device", current, json!({})).await;
                assert_ne!(release.is_error, Some(true));
            });
        }
    }

    #[test]
    fn each_reset_needs_one_listing_of_the_current_held_revision() {
        for changed in ["missing", "changed", "duplicate", "second"] {
            let hub = Hub {
                changed,
                ..Hub::default()
            };
            with_selection(hub, selected(), async |devices, hub| {
                let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                let result = data(&result);
                assert_eq!(result["verified"], false, "{changed}: {result}");
                let current = if changed == "second" {
                    assert_eq!(hub.bookings.lock().unwrap().len(), 2);
                    assert_eq!(
                        hub.steps(),
                        [
                            "a:hold",
                            "b:hold",
                            "b:install_app",
                            "a:disconnect_device",
                            "b:clear_app_data"
                        ]
                    );
                    "b"
                } else {
                    assert_eq!(hub.bookings.lock().unwrap().len(), 1);
                    assert_eq!(hub.steps(), ["a:hold"]);
                    "a"
                };
                assert_eq!(result["sessionId"], current.repeat(43));
                let release = call(devices, "disconnect_device", current, json!({})).await;
                assert_ne!(release.is_error, Some(true));
            });
        }
    }

    #[test]
    fn a_failed_second_install_preserves_the_first_replacement_without_replay() {
        let mut connect = selected();
        connect["match"].as_object_mut().unwrap().remove("form");
        connect["match"]["require"] =
            json!("tag=ci,form=phone,image=android-36.google_apis.arm64-v8a");
        let hub = Hub {
            declines: "c",
            ..Hub::default()
        };
        with_selection(hub, connect, async |devices, hub| {
            let result = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
            let result = data(&result);
            assert_eq!(result["verified"], false, "{result}");
            assert_eq!(result["sessionId"], "b".repeat(43));
            assert_eq!(
                hub.steps(),
                [
                    "a:hold",
                    "b:hold",
                    "b:install_app",
                    "a:disconnect_device",
                    "b:clear_app_data",
                    "c:hold",
                    "c:install_app",
                    "booking:cancel"
                ]
            );
            let last = hub.bookings.lock().unwrap()[2]["match"].clone();
            let wanted: tether_hub_link::choice::Match = serde_json::from_value(last).unwrap();
            let required = wanted.read().unwrap().requirements;
            assert_eq!(required.tags, ["ci"]);
            assert_eq!(required.traits["form"], "phone");
            assert_eq!(required.traits["image"], "android-36.google_apis.arm64-v8a");
            let release = call(devices, "disconnect_device", "b", json!({})).await;
            assert_ne!(release.is_error, Some(true));
        });
    }

    #[test]
    fn an_unversioned_hold_cannot_start_a_replacement() {
        with_selection(
            Hub::default(),
            json!({"sessionId":"a".repeat(43)}),
            async |devices, hub| {
                let before = hub.log.lock().unwrap().clone();
                let refused = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                assert_eq!(refused.is_error, Some(true), "{refused:?}");
                assert_eq!(refused.structured_content.unwrap()["code"], "requirements");
                assert_eq!(*hub.log.lock().unwrap(), before);
                let draft = call(devices, "list_captured_steps", "a", json!({})).await;
                assert_ne!(draft.is_error, Some(true));
                let release = call(devices, "disconnect_device", "a", json!({})).await;
                assert_ne!(release.is_error, Some(true));
            },
        );
    }

    #[test]
    fn an_adopted_booking_cannot_authorize_a_replacement_even_with_a_pin() {
        for pinned in [false, true] {
            let mut connect = json!({"bookingId":crate::library::booking_id()});
            if pinned {
                connect["sessionId"] = json!("a".repeat(43));
                connect["revision"] = connect["sessionId"].clone();
            }
            with_selection(Hub::default(), connect, async |devices, hub| {
                let before = hub.log.lock().unwrap().clone();
                let refused = call(devices, "capture_flow", "a", json!({"reset":"device"})).await;
                assert_eq!(refused.is_error, Some(true), "{refused:?}");
                assert_eq!(refused.structured_content.unwrap()["code"], "requirements");
                assert_eq!(*hub.log.lock().unwrap(), before);
                let draft = call(devices, "list_captured_steps", "a", json!({})).await;
                assert_ne!(draft.is_error, Some(true));
                let release = call(devices, "disconnect_device", "a", json!({})).await;
                assert_ne!(release.is_error, Some(true));
                assert_eq!(hub.steps(), ["a:hold", "a:disconnect_device"]);
            });
        }
    }

    #[test]
    fn a_verification_moves_the_hold_to_a_new_device_for_each_replay() {
        with_draft(Hub::default(), async |devices, hub| {
            let verified = call(devices, "capture_flow", "a", json!({"reset": "device"})).await;
            let answer = data(&verified);
            assert_eq!(answer["verified"], true, "{answer}");
            assert_eq!(answer["reset"], "device");
            assert_eq!(answer["sessionId"], "c".repeat(43));
            assert_eq!(
                hub.steps(),
                [
                    "a:hold",
                    "b:hold",
                    "b:install_app",
                    "a:disconnect_device",
                    "b:clear_app_data",
                    "c:hold",
                    "c:install_app",
                    "b:disconnect_device",
                    "c:clear_app_data",
                ]
            );
            // The old device is no longer held here, and the draft went with the hold.
            let old = call(devices, "press_key", "a", json!({"key": "enter"})).await;
            assert_eq!(old.is_error, Some(true));
            let listed = call(devices, "list_captured_steps", "c", json!({})).await;
            assert_ne!(listed.is_error, Some(true));

            // Every device was used by now: the held one stays, and nothing is replayed on it.
            let refused = call(devices, "capture_flow", "c", json!({"reset": "device"})).await;
            let answer = data(&refused);
            assert_eq!(answer["verified"], false);
            assert_eq!(answer["reason"], fresh::NONE_FREE);
            assert_eq!(answer["sessionId"], "c".repeat(43));
            assert_eq!(hub.steps().len(), 9);
            let released = call(devices, "disconnect_device", "c", json!({})).await;
            assert_ne!(released.is_error, Some(true));
        });
    }

    #[test]
    fn a_new_device_that_does_not_get_the_build_leaves_the_held_one() {
        let hub = Hub {
            declines: "b",
            ..Hub::default()
        };
        with_draft(hub, async |devices, hub| {
            let refused = call(devices, "capture_flow", "a", json!({"reset": "device"})).await;
            let answer = data(&refused);
            assert_eq!(answer["verified"], false);
            let reason = answer["reason"].as_str().unwrap();
            assert!(reason.starts_with(agent::INSTALL_DECLINED), "{reason}");
            assert!(
                reason.ends_with("The device you hold stays held."),
                "{reason}"
            );
            assert_eq!(answer["sessionId"], "a".repeat(43));
            assert_eq!(
                hub.steps(),
                ["a:hold", "b:hold", "b:install_app", "booking:cancel"]
            );
            let held = call(devices, "press_key", "a", json!({"key": "enter"})).await;
            assert_ne!(held.is_error, Some(true));
        });
    }
}
