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
use crate::fresh::{self, Asked, Fresh};
use crate::http_client::HttpClient;
use crate::spec::FleetDeviceAccess;

pub(super) const NOT_OFFERED: &str = "reset device is not offered here: the server needs --allow-installs and --allow-clear-state, virtual devices, and no --share-live, because people would watch the device that is let go. Nothing was reset.";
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
    ) -> Self {
        let asked = Asked {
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
    ) -> Result<(), String> {
        let (id, typing, tier, keep_nothing) = {
            let held = held.borrow();
            let tier = held.tier.clone();
            (
                held.id.clone(),
                held.typing.clone(),
                tier,
                held.keep_nothing,
            )
        };
        let asked = Asked {
            tier,
            keep_nothing,
            ..self.asked.clone()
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
        next.keep_nothing = keep_nothing;
        let mut old = held.replace(Box::new(next));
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

    use rmcp::model::CallToolResult;
    use serde_json::Value;
    use tether_hub_link::WsByteStream;
    use tether_hub_link::agent::{
        CAPTURE_READY, MAX_REPLY, MAX_REQUEST, PREPARE_CAPTURE, receive, send,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::super::{Devices, tools};
    use super::*;

    fn access() -> FleetDeviceAccess {
        FleetDeviceAccess {
            installs: true,
            clear_state: true,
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

    /// A hub with disposable devices `a`, `b` and `c`. Each is held once.
    #[derive(Default)]
    struct Hub {
        log: Mutex<Vec<String>>,
        /// The Mac declines the build on this one.
        declines: &'static str,
    }

    impl Hub {
        fn note(&self, letter: &str, tool: &str) {
            self.log.lock().unwrap().push(format!("{letter}:{tool}"));
        }

        fn row(&self, letter: &str) -> Value {
            let held = format!("{letter}:hold");
            json!({"sessionId": letter.repeat(43), "revision": letter.repeat(43), "kind": "simulator",
                "platform": "iOS", "osVersion": "26.5", "state": "booted",
                "capabilities": ["single_use"], "busy": self.log.lock().unwrap().contains(&held)})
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
            let rows = ["a", "b", "c"].map(|letter| self.row(letter));
            let (status, answer) = match path {
                "/api/v1/token" => (
                    200,
                    json!({"kind": "device", "scope": "control", "hub": {"features": ["booking-match"]}}),
                ),
                "/api/v1/devices" => (200, json!({ "items": rows })),
                _ if path.ends_with("/cancel") => {
                    self.note("booking", "cancel");
                    (200, json!({"status": "cancelled"}))
                }
                _ => {
                    assert!(path.starts_with("/api/v1/bookings/"), "{path}");
                    let free = rows.iter().find(|row| row["busy"] == false).unwrap();
                    (
                        200,
                        json!({"status": "reserved", "sessionId": free["sessionId"], "revision": free["revision"]}),
                    )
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
                    "resolve_flow_build" => text("com.example.Notes"),
                    "check_flow" => text("build-ready"),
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
        // The client for bookings has a runtime of its own, which must not end inside another one.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = HttpClient::hub(&origin, "--hub", Some("test")).unwrap();
        let devices = (Devices::new(&origin, "test", false, access()).unwrap())
            .with_booking(Arc::new(client), None);
        let hub = Arc::new(hub);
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
            let a = "a".repeat(43);
            for (tool, arguments) in [
                ("connect_device", json!({"revision": a, "capture": true})),
                ("launch_app", json!({"buildId": 7})),
                ("press_key", json!({"key": "enter"})),
            ] {
                let answer = call(&devices, tool, "a", arguments).await;
                assert_ne!(answer.is_error, Some(true), "{tool}: {answer:?}");
            }
            work(&devices, &*hub).await;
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
