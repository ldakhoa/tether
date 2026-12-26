//! What Swift implements for the hub's agents, as `tether-device-agent` asks for it: the Mac's
//! device sessions ([`FfiHubLinkHost`]), its devices' ports ([`FfiDevicePorts`]) and their live
//! pictures and touches ([`FfiDeviceScreens`]).

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use tether_core::model::TouchPoint;
use tether_device_agent::{
    AgentHost, DevicePorts, DeviceScreens, HoldAnswer, HoldRequest, HoldRestore, NetworkRequest,
    NetworkState, StartAnswer, VideoAnswer, VideoRequest,
};
use tether_hub_link::lease::port_list::PortList;
use tether_hub_link::lease::ports::broker::{Family, Socket};
use tether_hub_link::lease::screen::{Code, Codec, Feed, Format, Options, Pictures};

use super::saving::Saving;
use super::{
    FfiAgentAccess, FfiAgentRequest, FfiFlowNetworkRequest, FfiFlowVideoRequest,
    FfiFlowVideoResult, FfiHubLinkHost,
};
use crate::device_holds::FfiStartAnswer;
use crate::types::FfiTouch;
use crate::{on_runtime, runtime};

/// A TCP socket on this Mac's loopback interface, as the process that owns it sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiLoopbackSocket {
    /// Whether it is on `::1` rather than `127.0.0.1`.
    pub ipv6: bool,
    pub local_port: u16,
    /// The port at the other end, or none for a socket that listens.
    pub remote_port: Option<u16>,
}

/// What this Mac knows about the ports of its virtual devices. Implemented in Swift
/// (`DevicePorts` in `Packages/TetherHost`).
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDevicePorts: Send + Sync {
    /// Whether a process of simulator `device` has `socket` now. False when that is unknown.
    async fn simulator_owns(&self, device: String, socket: FfiLoopbackSocket) -> bool;

    /// Whether Tether or another tool of this Mac needs loopback port `port`, also while nothing
    /// listens on it. Answers at once.
    fn reserves_port(&self, port: u16) -> bool;

    /// The loopback port the adb daemon of emulator `device` answers on, while it runs.
    async fn adb_port(&self, device: String) -> Option<u16>;

    /// `token` signed with the adb key that emulator `device` trusts.
    async fn adb_sign(&self, device: String, token: Vec<u8>) -> Option<Vec<u8>>;
}

/// How the pictures of a held device's screen look from here on.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiScreenFormat {
    /// The picture as sent, in pixels.
    pub width: u32,
    pub height: u32,
    pub point_width: f64,
    pub point_height: f64,
    /// The screen's own pixels in one point.
    pub scale: f64,
    pub orientation: String,
}

/// Why a held device's screen sends no more pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScreenEnd {
    /// The device does not run.
    NotBooted,
    /// The Mac's owner lets nobody watch its devices.
    WatchingOff,
    /// The screen went away, as when the device restarts.
    ScreenLost,
}

impl From<FfiScreenEnd> for Code {
    fn from(end: FfiScreenEnd) -> Self {
        match end {
            FfiScreenEnd::NotBooted => Self::NotBooted,
            FfiScreenEnd::WatchingOff => Self::WatchingOff,
            FfiScreenEnd::ScreenLost => Self::ScreenLost,
        }
    }
}

/// Where the pictures of a held device's screen go. No call waits.
#[derive(uniffi::Object)]
pub struct FfiScreenSink {
    pictures: Arc<Pictures>,
    codec: Codec,
}

#[uniffi::export]
impl FfiScreenSink {
    /// Comes before the first picture, and again whenever it changes.
    pub fn format(&self, format: FfiScreenFormat) {
        self.pictures.format(Format {
            codec: self.codec,
            width: format.width,
            height: format.height,
            point_width: format.point_width,
            point_height: format.point_height,
            scale: format.scale,
            orientation: format.orientation,
        });
    }

    pub fn orientation(&self, orientation: String) {
        self.pictures.orientation(orientation);
    }

    /// One picture: H.264 in Annex B form, a key picture with its parameter sets first, or a
    /// JPEG file. `micros` is a clock that only runs forward.
    pub fn picture(&self, keyframe: bool, micros: u64, data: Vec<u8>) {
        self.pictures.picture(keyframe, micros, &data);
    }

    pub fn end(&self, reason: FfiScreenEnd) {
        self.pictures.end(reason.into());
    }

    /// The bytes that wait for the reader, for an encoder that slows down.
    pub fn queued_bytes(&self) -> u64 {
        self.pictures.queued_bytes() as u64
    }
}

/// The pictures of one device, while they are sent. Implemented in Swift.
#[uniffi::export(with_foreign)]
pub trait FfiScreenFeed: Send + Sync {
    /// The next picture is to be a key picture. Answers at once.
    fn keyframe(&self);

    /// No more pictures are wanted. Answers at once.
    fn stop(&self);
}

/// The live pictures and touches of this Mac's virtual devices, for the agent that holds one.
/// Implemented in Swift (`DeviceScreensBridge` in `Packages/TetherAgent`).
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDeviceScreens: Send + Sync {
    /// Starts to send the pictures of `device` to `sink` until the feed is stopped: H.264, or JPEG
    /// pictures at `jpeg_fps` a second. Answers at once; whatever goes wrong ends the sink.
    fn open_screen(
        &self,
        device: String,
        jpeg_fps: Option<u8>,
        sink: Arc<FfiScreenSink>,
    ) -> Arc<dyn FfiScreenFeed>;

    /// Changes the fingers on `device` now, and says whether the device took it.
    async fn send_touches(&self, device: String, touches: Vec<FfiTouch>) -> bool;
}

/// What a hold leaves to do on its device before the next owner gets it.
#[derive(uniffi::Object)]
pub struct FfiHoldRestore(HoldRestore);

#[uniffi::export]
impl FfiHoldRestore {
    /// Which kind of work this is. A hold has at most one of each kind.
    pub fn kind(&self) -> String {
        self.0.kind().into()
    }

    /// Waits for a step that is still on its way, puts everything back and says whether all of it
    /// is. After false it can be called again and goes on with what is left. The work goes on
    /// when the caller stops waiting.
    pub async fn run(&self) -> bool {
        let restore = self.0.clone();
        on_runtime(async move { restore.run().await }).await
    }
}

/// Hands `host` what an ended run of this Mac did not put back. The device's agents wait for it
/// from before this returns.
pub(super) fn hand_over_leftovers(
    lease: &Path,
    tools: &Arc<tether_core::tools::ToolHost>,
    host: &Arc<dyn FfiHubLinkHost>,
) {
    let sessions: Arc<dyn AgentHost> = Arc::new(Sessions(host.clone(), None));
    for (device, restore) in tether_device_agent::take_leftovers(lease, tools, &sessions) {
        let host = host.clone();
        runtime().spawn(async move {
            host.restore_leftover(device, Arc::new(FfiHoldRestore(restore)))
                .await;
        });
    }
}

/// The Mac's device sessions, and how the holder of a disposable worker's device saves it.
pub(super) struct Sessions(pub Arc<dyn FfiHubLinkHost>, pub Option<Arc<Saving>>);

/// What the Mac knows of its devices' ports.
struct Ports(Arc<dyn FfiDevicePorts>, Option<PortList>);

/// With `sandbox`, the only ports a simulator's apps reach on the Mac.
pub(super) fn ports(
    ports: Arc<dyn FfiDevicePorts>,
    sandbox: Option<PortList>,
) -> Arc<dyn DevicePorts> {
    Arc::new(Ports(ports, sandbox))
}

/// The Mac's live pictures of its devices.
struct Screens(Arc<dyn FfiDeviceScreens>);

pub(super) fn screens(screens: Arc<dyn FfiDeviceScreens>) -> Arc<dyn DeviceScreens> {
    Arc::new(Screens(screens))
}

/// Stops the pictures when it is dropped.
struct Running(Arc<dyn FfiScreenFeed>);

impl Feed for Running {
    fn keyframe(&self) {
        self.0.keyframe();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.stop();
    }
}

#[async_trait]
impl DeviceScreens for Screens {
    async fn open(
        &self,
        device: String,
        options: Options,
        pictures: Arc<Pictures>,
    ) -> Result<Box<dyn Feed>, Code> {
        let codec = match options.jpeg_fps {
            Some(_) => Codec::Jpeg,
            None => Codec::H264,
        };
        let sink = Arc::new(FfiScreenSink { pictures, codec });
        let feed = self.0.open_screen(device, options.jpeg_fps, sink);
        Ok(Box::new(Running(feed)))
    }

    async fn send_touches(&self, device: &str, touches: &[TouchPoint]) -> Result<(), Code> {
        let touches = touches.iter().map(FfiTouch::from).collect();
        let sent = self.0.send_touches(device.to_owned(), touches).await;
        sent.then_some(()).ok_or(Code::DeviceFailed)
    }
}

#[async_trait]
impl AgentHost for Sessions {
    async fn access(&self, device: String, owner: String, request: HoldRequest) -> HoldAnswer {
        let request = match request {
            HoldRequest::Claim => FfiAgentRequest::Claim,
            HoldRequest::Renew => FfiAgentRequest::Renew,
            HoldRequest::BeginFlowStart => FfiAgentRequest::BeginFlowStart,
            HoldRequest::BeginFlowRestart => FfiAgentRequest::BeginFlowRestart,
            HoldRequest::VerifyBooted => FfiAgentRequest::VerifyBooted,
            HoldRequest::VerifyShutdown => FfiAgentRequest::VerifyShutdown,
        };
        match self.0.agent_access(device, owner, request).await {
            FfiAgentAccess::Granted => HoldAnswer::Granted,
            FfiAgentAccess::Refused { message } => HoldAnswer::Refused { message },
            FfiAgentAccess::Load => HoldAnswer::Load,
            FfiAgentAccess::AnotherStarting => HoldAnswer::AnotherStarting,
            FfiAgentAccess::LowMemory => HoldAnswer::LowMemory,
            FfiAgentAccess::Capacity => HoldAnswer::Capacity,
            FfiAgentAccess::Limit { reason } => HoldAnswer::Limit { reason },
        }
    }

    async fn begin_start(&self, device: String, owner: String) -> StartAnswer {
        match self.0.begin_agent_start(device, owner).await {
            FfiStartAnswer::Go { note } => StartAnswer::Go { note },
            FfiStartAnswer::Refused { sentence } => StartAnswer::Refused { sentence },
        }
    }

    async fn start_refusal(&self, device: String, owner: String, restart: bool) -> Option<String> {
        self.0.agent_start_refusal(device, owner, restart).await
    }

    async fn end_start(&self, device: String, owner: String) {
        self.0.end_agent_start(device, owner).await;
    }

    async fn release(&self, device: String, owner: String) {
        self.0.release_agent(device, owner).await;
    }

    fn single_use(&self) -> bool {
        self.0.single_use()
    }

    async fn restore_after_hold(
        &self,
        device: String,
        owner: String,
        restore: HoldRestore,
    ) -> bool {
        let restore = Arc::new(FfiHoldRestore(restore));
        self.0.restore_after_hold(device, owner, restore).await
    }

    async fn save_baseline(
        &self,
        device: String,
        owner: String,
        name: String,
        save: String,
    ) -> Option<String> {
        match &self.1 {
            Some(saving) => (saving.begin(device, owner, name, save).await).map(str::to_owned),
            None => Some(tether_hub_link::agent::SAVE_NOT_OFFERED.into()),
        }
    }

    async fn flow_video(
        &self,
        device: String,
        owner: String,
        request: VideoRequest,
    ) -> VideoAnswer {
        let request = match request {
            VideoRequest::Start => FfiFlowVideoRequest::Start,
            VideoRequest::Stop => FfiFlowVideoRequest::Stop,
            VideoRequest::Read { offset, limit } => FfiFlowVideoRequest::Read { offset, limit },
        };
        match self.0.flow_video(device, owner, request).await {
            FfiFlowVideoResult::Unavailable => VideoAnswer::Unavailable,
            FfiFlowVideoResult::Started => VideoAnswer::Started,
            FfiFlowVideoResult::Finished { bytes, limited } => {
                VideoAnswer::Finished { bytes, limited }
            }
            FfiFlowVideoResult::Chunk { data } => VideoAnswer::Chunk { data },
        }
    }

    async fn simulator_network(
        &self,
        device: String,
        owner: String,
        request: NetworkRequest,
    ) -> Option<NetworkState> {
        let request = match request {
            NetworkRequest::Check => FfiFlowNetworkRequest::Check,
            NetworkRequest::Offline => FfiFlowNetworkRequest::Offline,
            NetworkRequest::Online => FfiFlowNetworkRequest::Online,
        };
        let state = self.0.flow_network(device, owner, request).await?;
        Some(NetworkState {
            was_offline: state.was_offline,
            offline: state.offline,
        })
    }
}

#[async_trait]
impl DevicePorts for Ports {
    async fn simulator_owns(&self, device: String, socket: Socket) -> bool {
        let socket = FfiLoopbackSocket {
            ipv6: socket.family == Family::V6,
            local_port: socket.local,
            remote_port: socket.remote,
        };
        self.0.simulator_owns(device, socket).await
    }

    fn reserves_port(&self, port: u16) -> bool {
        self.0.reserves_port(port)
    }

    fn sandbox_ports(&self) -> Option<PortList> {
        self.1.clone()
    }

    async fn adb_port(&self, device: String) -> Option<u16> {
        self.0.adb_port(device).await
    }

    async fn adb_sign(&self, device: String, token: Vec<u8>) -> Option<Vec<u8>> {
        self.0.adb_sign(device, token).await
    }
}
