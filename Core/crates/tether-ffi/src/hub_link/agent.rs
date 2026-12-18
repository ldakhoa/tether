use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tether_core::device::{PinchPath, with_cancellation};
use tether_core::device_holds::DeviceHolds;
use tether_core::host::AgentClient;
use tether_core::model::{DeviceKind, DevicePlatform, DeviceState, Point, Size};
use tether_core::tools::exec::observe_gesture;
use tether_core::tools::reach;
use tether_core::tools::remote::{INSTALL_NOBODY_TO_ASK, RemoteTools};
use tether_core::tools::{Content, ToolFailure, ToolHost, ToolOutput, ToolSession};
use tether_hub_link::agent::build::Staged;
use tether_hub_link::agent::local;
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::agent::{
    Admission, CAPTURE_READY, ClaimError, DeviceAgent, INSTALL_DECLINED, INSTALL_NEEDS_APPROVAL,
    NETWORK_READY, PREPARE_CAPTURE, PREPARE_NETWORK, Reply, Request, VIDEO_BYTES, VIDEO_CHUNK,
    VIDEO_READ, VIDEO_START, VIDEO_STOP,
};
use tether_hub_link::watch::{FRAME_LIMIT, FrameSize};
use tokio_util::sync::CancellationToken;

use crate::device_holds::FfiStartAnswer;

use super::{
    FfiAgentAccess, FfiAgentRequest, FfiFlowVideoRequest, FfiFlowVideoResult, FfiHubLinkHost,
};

tokio::task_local! {
    static FLOW_START: FlowStart;
}

struct FlowStart {
    restart: bool,
    wait: Cell<Option<Admission>>,
}

struct Lease {
    host: Arc<dyn FfiHubLinkHost>,
    device: String,
    owner: String,
}

impl Lease {
    async fn access(&self, request: FfiAgentRequest) -> Result<(), ClaimError> {
        match self
            .host
            .agent_access(self.device.clone(), self.owner.clone(), request)
            .await
        {
            FfiAgentAccess::Granted => Ok(()),
            FfiAgentAccess::Refused { message } => Err(ClaimError::Refused(message)),
            FfiAgentAccess::Load => Err(ClaimError::Waiting(Admission::Load)),
            FfiAgentAccess::AnotherStarting => Err(ClaimError::Waiting(Admission::AnotherStarting)),
            FfiAgentAccess::LowMemory => Err(ClaimError::Waiting(Admission::LowMemory)),
            FfiAgentAccess::Capacity => Err(ClaimError::Waiting(Admission::Capacity)),
        }
    }
}

#[async_trait]
impl DeviceHolds for Lease {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        if device_id != self.device {
            return Err("Another device was requested.".into());
        }
        self.access(FfiAgentRequest::Renew)
            .await
            .map_err(|error| error.to_string())
    }

    async fn release(&self, _: &str) -> bool {
        false
    }

    async fn begin_start(&self, device_id: &str) -> Result<Option<String>, String> {
        self.agent_call(device_id).await?;
        let Ok(restart) = FLOW_START.try_with(|start| start.restart) else {
            return match self
                .host
                .begin_agent_start(self.device.clone(), self.owner.clone())
                .await
            {
                FfiStartAnswer::Go { note } => Ok(note),
                FfiStartAnswer::Refused { sentence } => Err(sentence),
            };
        };
        let request = if restart {
            FfiAgentRequest::BeginFlowRestart
        } else {
            FfiAgentRequest::BeginFlowStart
        };
        match self.access(request).await {
            Ok(()) => Ok(None),
            Err(ClaimError::Refused(message)) => Err(message),
            Err(ClaimError::Waiting(reason)) => {
                FLOW_START.with(|start| start.wait.set(Some(reason)));
                Err(reason.to_string())
            }
        }
    }

    async fn end_start(&self, device_id: &str) {
        self.host
            .end_agent_start(device_id.into(), self.owner.clone())
            .await;
    }
}

struct RemoteAgent {
    lease: Arc<Lease>,
    tools: Arc<ToolHost>,
    session: ToolSession,
    screen: Mutex<Option<Screen>>,
    watch_size: FrameSize,
    recording: AtomicBool,
}

struct Screen {
    token: String,
    sent: bool,
    size: FrameSize,
    width: f64,
    height: f64,
}

impl Screen {
    // Video setup and rotation also capture screen geometry. They must
    // not suppress a static image that the hub has never received.
    fn watch_token(&self) -> Option<String> {
        self.sent.then(|| self.token.clone())
    }

    fn pinch_radii(&self, center: Point, scale: f64) -> [f64; 2] {
        let path = PinchPath::new(center, scale, Some(Size::new(self.width, self.height)));
        [path.start_radius / self.width, path.end_radius / self.width]
    }

    fn normalize(&self, point: Point) -> [f64; 2] {
        [
            (point.x / self.width).clamp(0.0, 1.0),
            (point.y / self.height).clamp(0.0, 1.0),
        ]
    }
}

pub(super) fn open(
    host: Arc<dyn FfiHubLinkHost>,
    tools: Arc<ToolHost>,
    device: String,
    watch_size: FrameSize,
) -> Option<Arc<dyn DeviceAgent>> {
    // Fleet requires a Mac configured to manage device holds.
    tools.holds.as_ref()?;
    let client = AgentClient::new("Fleet agent");
    let lease = Arc::new(Lease {
        host,
        device: device.clone(),
        owner: client.id.clone(),
    });
    let session = ToolSession::new(tools.clone(), client).pin_virtual_device(device, lease.clone());
    Some(Arc::new(RemoteAgent {
        lease,
        tools,
        session,
        screen: Mutex::default(),
        watch_size,
        recording: AtomicBool::new(false),
    }))
}

/// The fleet client's answer to an install: only fixed sentences leave the Mac.
fn install_reply(result: Result<ToolOutput, ToolFailure>) -> Reply {
    match result {
        Ok(output) if !output.is_error => Reply::Done {
            text: "Build installed.".into(),
        },
        Err(ToolFailure::Denied(_)) => failed(INSTALL_DECLINED),
        Err(ToolFailure::Cancelled) => failed("Install cancelled. Check the device state."),
        Err(ToolFailure::Failed(message)) if message == INSTALL_NOBODY_TO_ASK => {
            failed(INSTALL_NEEDS_APPROVAL)
        }
        _ => failed("Install failed. Check the build, device and approval on the Mac."),
    }
}

fn failed(reason: &str) -> Reply {
    Reply::Failed {
        message: reason.into(),
    }
}

fn video_request(request: &Request) -> Option<FfiFlowVideoRequest> {
    match request.tool.as_str() {
        VIDEO_START if request.arguments.is_empty() => Some(FfiFlowVideoRequest::Start),
        VIDEO_STOP if request.arguments.is_empty() => Some(FfiFlowVideoRequest::Stop),
        VIDEO_READ if request.arguments.len() == 1 => {
            let index = request.arguments.get("seq")?.as_u64()?;
            let offset = index.checked_mul(VIDEO_CHUNK)?;
            (offset < VIDEO_BYTES).then_some(FfiFlowVideoRequest::Read {
                offset,
                limit: VIDEO_CHUNK,
            })
        }
        _ => None,
    }
}

impl RemoteAgent {
    async fn prepare_flow(&self, cancel: CancellationToken, capture: bool) -> Result<(), Reply> {
        let prepare = with_cancellation(cancel.clone(), async {
            if capture {
                self.session.prepare_flow_capture().await
            } else {
                self.session.prepare_flow_network().await
            }
        });
        let result = tokio::time::timeout(std::time::Duration::from_secs(8), prepare).await;
        if matches!(result, Ok(Ok(()))) && !cancel.is_cancelled() {
            Ok(())
        } else if capture {
            Err(failed(
                "Cannot prepare capture. Check the keyboard, airplane mode and the hold.",
            ))
        } else {
            Err(failed(
                "Cannot confirm the device network. Check airplane mode and the hold.",
            ))
        }
    }

    async fn video(&self, request: FfiFlowVideoRequest, cancel: CancellationToken) -> Reply {
        let unavailable = || failed("No flow video available.");
        if !self.renew().await || cancel.is_cancelled() {
            return unavailable();
        }
        if matches!(request, FfiFlowVideoRequest::Start) {
            *self.screen.lock().unwrap() = None;
            if self.frame().await.is_none() {
                return Reply::Done {
                    text: "video-no-keyframe".into(),
                };
            }
            if cancel.is_cancelled() {
                return unavailable();
            }
        } else if matches!(request, FfiFlowVideoRequest::Stop) {
            self.recording.store(false, Ordering::Relaxed);
        }
        match self
            .lease
            .host
            .flow_video(self.lease.device.clone(), self.lease.owner.clone(), request)
            .await
        {
            FfiFlowVideoResult::Started => {
                self.recording.store(true, Ordering::Relaxed);
                Reply::Done {
                    text: "video-started".into(),
                }
            }
            FfiFlowVideoResult::Finished { bytes, limited }
                if (1..=VIDEO_BYTES).contains(&bytes) =>
            {
                Reply::FlowVideo { bytes, limited }
            }
            FfiFlowVideoResult::Chunk { data }
                if (1..=VIDEO_CHUNK).contains(&(data.len() as u64)) =>
            {
                Reply::VideoChunk {
                    data: STANDARD.encode(data),
                }
            }
            _ => unavailable(),
        }
    }
}

#[async_trait]
impl DeviceAgent for RemoteAgent {
    async fn claim(&self) -> Result<(), ClaimError> {
        let id = &self.lease.device;
        if self.tools.registry.exact_virtual_device(id).await.is_none() {
            return Err("No such virtual device.".into());
        }
        self.lease.access(FfiAgentRequest::Claim).await
    }

    async fn renew(&self) -> bool {
        self.lease.access(FfiAgentRequest::Renew).await.is_ok()
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        let device = &self.lease.device;
        let descriptor = self.tools.registry.exact_virtual_device(device).await?;
        if !descriptor.is_booted() {
            return None;
        }
        let (mut size, have) = match self.screen.lock().ok()?.as_ref() {
            Some(screen) => (screen.size, screen.watch_token()),
            None => (
                self.watch_size.for_platform(descriptor.platform.as_str()),
                None,
            ),
        };
        let (info, data) = loop {
            let mut args = size.request(have.as_deref());
            args.insert("device".into(), json!(device));
            let output = self.session.call("watch_frame", &args).await.ok()?;
            let info: Value = serde_json::from_str(&output.joined_text()).ok()?;
            let data = output.content.into_iter().find_map(|part| match part {
                Content::Image {
                    data,
                    mime_type: "image/png",
                } => Some(data),
                _ => None,
            })?;
            if data.len() > FRAME_LIMIT {
                size = size.smaller()?;
                continue;
            }
            if !size.accepts(&data) {
                return None;
            }
            break (info, data);
        };
        let screen = Screen {
            sent: false,
            token: info["frame"].as_str()?.to_owned(),
            size,
            width: info["point_width"].as_f64()?,
            height: info["point_height"].as_f64()?,
        };
        if screen.width <= 0.0 || screen.height <= 0.0 {
            return None;
        }
        *self.screen.lock().ok()? = Some(screen);
        Some(data)
    }

    fn frame_sent(&self) {
        if let Ok(mut screen) = self.screen.lock()
            && let Some(screen) = screen.as_mut()
        {
            screen.sent = true;
        }
    }

    async fn release(&self) {
        self.lease
            .host
            .release_agent(self.lease.device.clone(), self.lease.owner.clone())
            .await;
        self.session.close().await;
    }

    async fn install(&self, build: &Staged, cancel: CancellationToken) -> Reply {
        let Some(path) = build.path().to_str() else {
            return failed("The Mac could not stage this build.");
        };
        let result = RemoteTools::new(self.tools.clone())
            .install_fleet_build(
                self.session.client(),
                &self.lease.device,
                self.lease.clone(),
                path,
                cancel,
            )
            .await;
        install_reply(result)
    }

    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply {
        if let Some(video) = video_request(&request) {
            return self.video(video, cancel).await;
        }
        if matches!(request.tool.as_str(), PREPARE_NETWORK | PREPARE_CAPTURE)
            && request.arguments.is_empty()
        {
            let capture = request.tool == PREPARE_CAPTURE;
            return match self.prepare_flow(cancel, capture).await {
                Ok(()) => Reply::Done {
                    text: if capture {
                        CAPTURE_READY
                    } else {
                        NETWORK_READY
                    }
                    .into(),
                },
                Err(reply) => reply,
            };
        }
        if matches!(request.tool.as_str(), local::CHECK | local::CHECK_SHUTDOWN) {
            // The Mac verifies the exact virtual registration, expected state
            // and named lease together. Never authorize using the hub inventory.
            let verify = if request.tool == local::CHECK_SHUTDOWN {
                FfiAgentRequest::VerifyShutdown
            } else {
                FfiAgentRequest::VerifyBooted
            };
            if request.arguments.len() == 1
                && let Some(nonce) = request.arguments.get("nonce").and_then(Value::as_str)
                && let Some(text) = local::proof(&self.lease.device, nonce)
                && !cancel.is_cancelled()
                && self.lease.access(verify).await.is_ok()
                && !cancel.is_cancelled()
            {
                return Reply::Done { text };
            }
            return failed("Local device unavailable.");
        }
        if request.tool == "check_flow" && request.arguments.is_empty() {
            if self
                .tools
                .registry
                .exact_virtual_device(&self.lease.device)
                .await
                .is_some_and(|device| device.is_booted())
                && self.renew().await
                && !cancel.is_cancelled()
            {
                return Reply::Done {
                    text: "flow-ready".into(),
                };
            }
            return failed("Flow replay requires control of a running virtual device.");
        }
        let Some((tool, mut arguments)) = request.operation() else {
            return failed("Unsupported device operation or arguments.");
        };
        arguments.insert("device".into(), Value::String(self.lease.device.clone()));
        let tier = request.service_tier();
        let restart = if tier.is_some() {
            let Some(device) = self
                .tools
                .registry
                .exact_virtual_device(&self.lease.device)
                .await
            else {
                return failed("No such virtual device.");
            };
            if device.kind != DeviceKind::Simulator
                || !matches!(device.state, DeviceState::Booted | DeviceState::Shutdown)
                || !ServiceTier::supported(device.platform.as_str(), &device.os_version)
            {
                return failed("Service tiers need an available iOS or iPadOS 18.5+ simulator.");
            }
            device.is_booted()
        } else {
            false
        };
        let boot_network = if tool == "boot_device" && tier.is_none() {
            self.tools
                .registry
                .exact_virtual_device(&self.lease.device)
                .await
                .filter(|device| {
                    device.kind == DeviceKind::Emulator
                        && device.platform == DevicePlatform::Android
                        && device.state == DeviceState::Shutdown
                })
                .map(|_| cancel.clone())
        } else {
            None
        };
        let call = observe_gesture(with_cancellation(cancel, async {
            if let Some(tier) = tier {
                self.session
                    .start_with_services(json!(tier).to_string(), restart)
                    .await
            } else {
                self.session.call(tool, &arguments).await
            }
        }));
        let (result, gesture) = if request.immediate_start() {
            let (outcome, wait) = FLOW_START
                .scope(
                    FlowStart {
                        restart,
                        wait: Cell::new(None),
                    },
                    async { (call.await, FLOW_START.with(|start| start.wait.get())) },
                )
                .await;
            if let (Err(ToolFailure::Failed(_)), Some(reason)) = (&outcome.0, wait) {
                return Reply::Waiting { reason };
            }
            outcome
        } else {
            call.await
        };
        let targeted = matches!(tool, "tap" | "long_press" | "double_tap" | "pinch")
            && ["ref", "identifier", "label"]
                .iter()
                .any(|key| arguments.contains_key(*key));
        let output = match result {
            Ok(output) if !output.is_error => output,
            Err(ToolFailure::Denied(_)) => {
                return failed("The Mac denied this operation or the hold ended.");
            }
            Err(ToolFailure::Invalid(_)) => return failed("Check the device tool's arguments."),
            Err(ToolFailure::Cancelled) => return failed("Cancelled."),
            other => {
                if tool == "boot_device"
                    && let Err(ToolFailure::Failed(message)) = &other
                    && message == tether_hub_link::agent::START_STORAGE_FAILURE
                {
                    return failed(tether_hub_link::agent::START_STORAGE_FAILURE);
                }
                if let Err(ToolFailure::Failed(message)) = &other
                    && let Some(reason) = tether_core::flow::paste_warning(tool, message)
                {
                    return failed(reason);
                }
                if let Err(ToolFailure::Failed(message)) = &other {
                    if targeted
                        && let Some(reason) = reach::target_refusal(
                            message,
                            arguments.get("ref").and_then(Value::as_str),
                        )
                    {
                        return failed(reason);
                    }
                    if let Some(reason) = reach::remote_reason(message, &arguments) {
                        return failed(&reason);
                    }
                }
                return failed(
                    "The device operation failed. Check the device state and refresh the UI tree.",
                );
            }
        };
        if let Some(cancel) = boot_network
            && let Err(reply) = self.prepare_flow(cancel, false).await
        {
            return reply;
        }
        let verified = targeted.then(|| reach::receipt(&output.joined_text()).is_some());
        let recording = self.recording.load(Ordering::Relaxed);
        if recording && matches!(request.tool.as_str(), "rotate" | "fold") {
            *self.screen.lock().unwrap() = None;
            let _ = self.frame().await;
        }
        if let Some(gesture) = gesture
            && let Ok(screen) = self.screen.lock()
            && let Some(screen) = screen.as_ref()
        {
            return Reply::Gesture {
                point: screen.normalize(gesture.start),
                end: gesture.end.map(|point| screen.normalize(point)),
                pinch_radii: if recording && tool == "pinch" {
                    arguments
                        .get("scale")
                        .and_then(Value::as_f64)
                        .map(|scale| screen.pinch_radii(gesture.start, scale))
                } else {
                    None
                },
                verified,
            };
        }
        match tool {
            "rotate" if arguments.contains_key("timeout_ms") => Reply::Done {
                text: output.joined_text(),
            },
            "screenshot" => {
                for part in output.content {
                    if let Content::Image { data, mime_type } = part
                        && matches!(mime_type, "image/png" | "image/jpeg")
                        && data.len() <= 8 * 1024 * 1024
                    {
                        return Reply::Image {
                            mime: mime_type.to_owned(),
                            data: STANDARD.encode(data),
                        };
                    }
                }
                failed("No supported screenshot within 8 MiB.")
            }
            "describe_ui" => {
                let text = output.joined_text();
                if text.len() > 2 * 1024 * 1024 {
                    return failed("This UI tree exceeds 2 MiB.");
                }
                Reply::Done { text }
            }
            _ => Reply::delivered(verified),
        }
    }
}

#[cfg(test)]
mod video_tests {
    use super::*;

    fn parse(tool: &str, arguments: Value) -> Option<FfiFlowVideoRequest> {
        video_request(&Request {
            tool: tool.into(),
            arguments: arguments.as_object().unwrap().clone(),
        })
    }

    #[test]
    fn accepts_only_path_free_recording_commands_and_checked_chunk_offsets() {
        assert!(matches!(
            parse(VIDEO_START, json!({})),
            Some(FfiFlowVideoRequest::Start)
        ));
        assert!(matches!(
            parse(VIDEO_STOP, json!({})),
            Some(FfiFlowVideoRequest::Stop)
        ));
        for tool in [VIDEO_START, VIDEO_STOP, VIDEO_READ] {
            assert!(parse(tool, json!({"path":"movie.mp4"})).is_none());
            assert!(parse(tool, json!({"seq":0,"device":"other"})).is_none());
        }
        for invalid in [
            json!({}),
            json!({"seq":-1}),
            json!({"seq":"0"}),
            json!({"seq":0.5}),
            json!({"seq":u64::MAX}),
            json!({"seq":VIDEO_BYTES / VIDEO_CHUNK}),
        ] {
            assert!(parse(VIDEO_READ, invalid).is_none());
        }
        assert!(
            matches!(parse(VIDEO_READ, json!({"seq":VIDEO_BYTES / VIDEO_CHUNK - 1})),
            Some(FfiFlowVideoRequest::Read {offset,limit}) if offset == VIDEO_BYTES - VIDEO_CHUNK && limit == VIDEO_CHUNK)
        );
    }

    #[test]
    fn an_install_nobody_could_approve_says_so_and_nothing_else_leaves_the_mac() {
        let reply = install_reply(Err(ToolFailure::Failed(INSTALL_NOBODY_TO_ASK.into())));
        assert!(
            matches!(reply, Reply::Failed { ref message } if message == INSTALL_NEEDS_APPROVAL)
        );
        let reply = install_reply(Err(ToolFailure::Denied("declined".into())));
        assert!(matches!(reply, Reply::Failed { ref message } if message == INSTALL_DECLINED));
        let reply = install_reply(Err(ToolFailure::Failed(
            "Could not install /Users/someone/private.app".into(),
        )));
        assert!(
            matches!(reply, Reply::Failed { ref message } if !message.contains("someone") && message.starts_with("Install failed."))
        );
    }

    #[test]
    fn geometry_alone_does_not_suppress_the_first_watch_frame() {
        let mut screen = Screen {
            token: "static".into(),
            sent: false,
            size: FrameSize::negotiated(None),
            width: 400.0,
            height: 800.0,
        };
        assert!(screen.watch_token().is_none());
        screen.sent = true;
        assert_eq!(screen.watch_token().as_deref(), Some("static"));
    }

    #[test]
    fn pinch_paths_follow_the_host_screen_and_edge_constraints() {
        let screen = Screen {
            sent: false,
            token: String::new(),
            size: FrameSize::negotiated(None),
            width: 400.0,
            height: 800.0,
        };
        assert_eq!(
            screen.pinch_radii(Point::new(200.0, 400.0), 4.0),
            [0.1, 0.4]
        );
        assert_eq!(
            screen.pinch_radii(Point::new(24.0, 400.0), 0.25),
            [0.05, 0.05]
        );
    }
}
