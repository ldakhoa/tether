//! UniFFI bindings for `tether-remote`. `Scripts/build-remote-core.sh` turns this crate into a
//! static library and Swift sources for `Packages/TetherRemote`.
//!
//! The protocol types are the core crate's own, exposed with `#[uniffi::remote]` (the field lists
//! below must match the core definitions; the compiler checks they do). The connections are
//! objects with interior locking, so Swift can call them from any thread, one call at a time.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tether_remote::bitrate::LinkObservation;
use tether_remote::connection::{ClientConfig, HostConfig, PairedHost, TrustedClient};
use tether_remote::geometry::{Point, Rect, Size};
use tether_remote::latency::{ClockSync, FrameStats, FrameStatsSnapshot};
use tether_remote::pairing::{PairingAddress, PairingLink};
use tether_remote::*;

uniffi::setup_scaffolding!("tether_remote_ffi");

// MARK: - Protocol types

#[uniffi::remote(Record)]
pub struct VersionRange {
    pub min: u16,
    pub max: u16,
}

#[uniffi::remote(Record)]
pub struct KeyPair {
    pub private_key: Vec<u8>,
    pub public_key: Vec<u8>,
}

#[uniffi::remote(Enum)]
pub enum DeviceKind {
    Simulator,
    Emulator,
    Physical,
}

#[uniffi::remote(Enum)]
pub enum DevicePlatform {
    Ios,
    IpadOs,
    WatchOs,
    TvOs,
    VisionOs,
    Android,
}

#[uniffi::remote(Enum)]
pub enum DeviceState {
    Shutdown,
    Booting,
    Booted,
    ShuttingDown,
    Unavailable,
}

#[uniffi::remote(Enum)]
pub enum Orientation {
    Portrait,
    LandscapeLeft,
    PortraitUpsideDown,
    LandscapeRight,
}

#[uniffi::remote(Enum)]
pub enum HardwareButton {
    Home,
    Lock,
    VolumeUp,
    VolumeDown,
    Siri,
    AppSwitcher,
}

#[uniffi::remote(Enum)]
pub enum TouchPhase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

#[uniffi::remote(Record)]
pub struct TouchPoint {
    pub finger: u8,
    pub phase: TouchPhase,
    pub x: f32,
    pub y: f32,
}

#[uniffi::remote(Record)]
pub struct KeyPress {
    pub usage: u16,
    pub modifiers: u8,
}

#[uniffi::remote(Record)]
pub struct DeviceCapabilities {
    pub touch: bool,
    pub multi_touch: bool,
    pub keyboard: bool,
    pub buttons: bool,
    pub rotation: bool,
}

#[uniffi::remote(Enum)]
pub enum Posture {
    Closed,
    HalfOpen,
    Open,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum FoldTarget {
    Posture(Posture),
    /// Degrees from 0 (closed) to 180 (flat).
    HingeAngle(f64),
}

#[uniffi::remote(Record)]
pub struct FoldableState {
    pub posture: Posture,
    pub hinge_angle: Option<f64>,
    /// The presets the host accepts, in toolbar order.
    pub settable: Vec<Posture>,
    pub angle_settable: bool,
    pub unsupported_reason: Option<String>,
    /// Changes when the stream switches to a different display.
    pub display_revision: u32,
}

#[uniffi::remote(Enum)]
pub enum Appearance {
    Dark,
    Light,
}

#[uniffi::remote(Enum)]
pub enum FoldableDisplayKind {
    Cover,
    Inner,
}

#[uniffi::remote(Record)]
pub struct FoldableScreenMesh {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
    pub screen_col_start: u16,
    pub screen_col_end: u16,
    pub screen_row_start: u16,
    pub screen_row_end: u16,
    pub screen_x: f32,
    pub screen_y: f32,
    pub screen_width: f32,
    pub screen_height: f32,
    pub points: Vec<f32>,
    pub depths: Vec<f32>,
    pub outline: Vec<f32>,
    pub display_width: f32,
    pub display_height: f32,
}

#[uniffi::remote(Record)]
pub struct FoldableButtonRegion {
    pub button: HardwareButton,
    pub outline: Vec<f32>,
    pub centre_x: f32,
    pub centre_y: f32,
    pub depth: f32,
}

#[uniffi::remote(Record)]
pub struct FoldableModelFrame {
    pub stream_id: u32,
    pub sequence: u64,
    pub active_display: FoldableDisplayKind,
    pub previewing_opening: bool,
    pub hinge_angle: f32,
    pub settled: bool,
    pub view_width: f32,
    pub view_height: f32,
    pub shell_png: Vec<u8>,
    pub shell_x: f32,
    pub shell_y: f32,
    pub shell_width: f32,
    pub shell_height: f32,
    pub meshes: Vec<FoldableScreenMesh>,
    pub buttons: Vec<FoldableButtonRegion>,
    pub presentation_micros: Option<u64>,
}

/// A device and one continuous registration. This value conveys no permissions.
#[uniffi::remote(Record)]
pub struct RegisteredRemoteDevice {
    pub device: RemoteDevice,
    pub registration_id: String,
}

/// What the host knows of a device's looks beyond its marketing name (version 17).
#[uniffi::remote(Record)]
pub struct RemoteDeviceAppearance {
    pub device_id: String,
    pub model_identifier: Option<String>,
    pub enclosure_color: Option<String>,
}

#[uniffi::remote(Record)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub platform: DevicePlatform,
    pub os_version: String,
    pub model_name: String,
    pub state: DeviceState,
    pub unavailability_reason: Option<String>,
    pub can_boot: bool,
}

#[uniffi::remote(Enum)]
pub enum VideoCodec {
    H264,
    Hevc,
    Mjpeg,
}

#[uniffi::remote(Record)]
pub struct StreamRequest {
    pub device_id: String,
    pub max_fps: u8,
    pub max_long_side: u32,
    pub codecs: Vec<VideoCodec>,
}

#[uniffi::remote(Record)]
pub struct StreamInfo {
    pub stream_id: u32,
    pub device_id: String,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub point_width: f32,
    pub point_height: f32,
    pub orientation: Orientation,
    pub capabilities: DeviceCapabilities,
}

#[uniffi::remote(Record)]
pub struct VideoFrame {
    pub stream_id: u32,
    pub sequence: u64,
    pub capture_time_us: u64,
    pub keyframe: bool,
    pub parameter_sets: Vec<Vec<u8>>,
    pub data: Vec<u8>,
}

#[uniffi::remote(Record)]
pub struct StreamFeedback {
    pub stream_id: u32,
    pub frames_received: u32,
    pub frames_dropped: u32,
    pub latency_ms: f32,
    pub backlog_bytes: u32,
}

#[uniffi::remote(Enum)]
pub enum ErrorCode {
    DeviceNotFound,
    NotBooted,
    Unsupported,
    Failed,
    Busy,
}

#[uniffi::remote(Record)]
pub struct RemoteError {
    pub code: ErrorCode,
    pub message: String,
}

#[uniffi::remote(Enum)]
pub enum ReplyResult {
    Done,
    StreamStarted(StreamInfo),
    Screenshot {
        png: Vec<u8>,
        orientation: Orientation,
    },
    Failed(RemoteError),
    Tools {
        tools: Vec<RemoteTool>,
    },
    Tool(ToolResult),
}

#[uniffi::remote(Record)]
pub struct RemoteTool {
    pub name: String,
    pub title: String,
}

#[uniffi::remote(Record)]
pub struct ToolImage {
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[uniffi::remote(Record)]
pub struct ToolResult {
    pub text: String,
    pub images: Vec<ToolImage>,
    pub is_error: bool,
    pub truncated: bool,
}

#[uniffi::remote(Enum)]
pub enum RemoteAgentServerStatus {
    Stopped,
    Running { agents: u32 },
    Failed(String),
}

#[uniffi::remote(Record)]
pub struct RemoteAgentServer {
    pub status: RemoteAgentServerStatus,
    pub address: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum RemoteActivityOutcome {
    Running,
    Succeeded,
    Failed(String),
    Denied,
}

#[uniffi::remote(Record)]
pub struct RemoteActivity {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub device_id: Option<String>,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub outcome: RemoteActivityOutcome,
    pub by_this_client: bool,
}

#[uniffi::remote(Record)]
pub struct RemoteAgentSetup {
    pub client: String,
    pub snippet: String,
    pub hint: String,
}

#[uniffi::remote(Record)]
pub struct RemoteAgents {
    pub server: RemoteAgentServer,
    pub driving: Vec<String>,
    pub replaces: bool,
    pub activity: Vec<RemoteActivity>,
    pub setup: Vec<RemoteAgentSetup>,
}

#[uniffi::remote(Enum)]
pub enum RemoteSessionHolder {
    You,
    Person { name: String },
    Agent { name: Option<String> },
}

#[uniffi::remote(Record)]
pub struct RemoteDeviceSession {
    pub device_id: String,
    pub holder: RemoteSessionHolder,
    pub since_ms: u64,
    pub waiting_ms_left: Option<u64>,
}

#[uniffi::remote(Enum)]
pub enum RemoteSessionEndReason {
    TakenOver { by: String },
    Expired,
    Revoked,
    Stopped,
}

#[uniffi::remote(Record)]
pub struct RemoteSessionEnded {
    pub device_id: String,
    pub device_name: String,
    pub reason: RemoteSessionEndReason,
    pub at_ms: u64,
}

#[uniffi::remote(Enum)]
pub enum AudioCodec {
    Opus,
}

#[uniffi::remote(Enum)]
pub enum SoundStatus {
    Available,
    Playing {
        codec: AudioCodec,
        sample_rate: u32,
        channels: u8,
    },
    Unavailable {
        reason: String,
    },
    HeldByOther,
    PermissionMissing {
        reason: String,
    },
}

#[uniffi::remote(Record)]
pub struct RemoteDeviceSound {
    pub device_id: String,
    pub status: SoundStatus,
}

#[uniffi::remote(Record)]
pub struct SoundPacket {
    pub device_id: String,
    pub sequence: u64,
    pub capture_time_us: u64,
    pub frames: u32,
    pub data: Vec<u8>,
}

#[uniffi::remote(Enum)]
pub enum GoodbyeReason {
    ServerStopping,
    Revoked,
    ClientLeaving,
}

#[uniffi::remote(Enum)]
pub enum ClientMessage {
    SubscribeDevices,
    Boot {
        request_id: u32,
        device_id: String,
    },
    Shutdown {
        request_id: u32,
        device_id: String,
    },
    StartStream {
        request_id: u32,
        request: StreamRequest,
    },
    StopStream {
        stream_id: u32,
    },
    RequestKeyframe {
        stream_id: u32,
    },
    Feedback(StreamFeedback),
    Touches {
        device_id: String,
        touches: Vec<TouchPoint>,
    },
    Button {
        device_id: String,
        button: HardwareButton,
    },
    Text {
        device_id: String,
        text: String,
    },
    Key {
        device_id: String,
        key: KeyPress,
    },
    SetOrientation {
        request_id: u32,
        device_id: String,
        orientation: Orientation,
    },
    Screenshot {
        request_id: u32,
        device_id: String,
    },
    Ping {
        nonce: u64,
        client_time_us: u64,
    },
    Goodbye {
        reason: GoodbyeReason,
    },
    ListTools {
        request_id: u32,
    },
    CallTool {
        request_id: u32,
        device_id: String,
        tool: String,
        arguments_json: String,
    },
    /// Folds a device. Replied to with Done or Failed (version 3).
    SetPosture {
        request_id: u32,
        device_id: String,
        target: FoldTarget,
    },
    /// Touches for a foldable's displayed screen (version 3). Stale revisions are dropped.
    FoldableTouches {
        stream_id: u32,
        display_revision: u32,
        touches: Vec<TouchPoint>,
    },
    /// Configures host-rendered 3D foldable model frames for `stream_id` (version 4).
    ConfigureFoldableModel {
        stream_id: u32,
        enabled: bool,
        view_width: f32,
        view_height: f32,
        pixels_per_point: f32,
        appearance: Appearance,
    },
    /// Acknowledges a rendered 3D model frame so the host can pace animation frames (version 4).
    FoldableModelAck {
        stream_id: u32,
        sequence: u64,
    },
    /// One chunk of a browser media import (version 5). Offset zero starts a new file.
    /// Each chunk gets Done or Failed. The last chunk gets its reply after import.
    MediaUploadChunk {
        request_id: u32,
        device_id: String,
        file_extension: String,
        offset: u32,
        total_bytes: u32,
        data: Vec<u8>,
    },
    /// Asks for `Agents` now and after every change (version 6).
    SubscribeAgents,
    /// One chunk of an app file a browser sends for the host to install (version 9). Offset zero
    /// starts a new upload. The last chunk gets its reply after the install.
    AppUploadChunk {
        request_id: u32,
        device_id: String,
        file_name: String,
        offset: u32,
        total_bytes: u32,
        data: Vec<u8>,
    },
    /// Gives up the app upload to a device (version 9).
    CancelAppUpload {
        device_id: String,
    },
    /// The devices the client shows now (version 10).
    ShowDevices {
        device_ids: Vec<String>,
    },
    /// Ends this person's session on a device (version 10).
    EndSession {
        request_id: u32,
        device_id: String,
    },
    /// Legacy device-only takeover (version 10). Current hosts must refuse it.
    TakeOver {
        request_id: u32,
        device_id: String,
    },
    /// The one device whose sound the client wants, or none (version 11).
    Listen {
        device_id: Option<String>,
    },
    Microphone {
        stream_id: u32,
        microphone_id: u32,
        active: bool,
    },
    MicrophonePacket {
        microphone_id: u32,
        data: Vec<u8>,
    },
    ResumeSession {
        request_id: u32,
        device_id: String,
        session_id: String,
    },
    /// Confirm takeover of the hold displayed to the user (version 14).
    TakeOverExact {
        request_id: u32,
        device_id: String,
        takeover_id: String,
    },
    /// The full set on screen, including the subset that may never claim a free device.
    ShowDeviceViews {
        device_ids: Vec<String>,
        preview_ids: Vec<String>,
    },
    /// Refuse the stream if the observed hold ended and the device is now free.
    PreviewStream {
        request_id: u32,
        request: StreamRequest,
    },
    /// The client has this video frame and all before it; needs version 18. A client's connection
    /// sends it by itself.
    VideoAck {
        stream_id: u32,
        sequence: u64,
    },
}

#[uniffi::remote(Enum)]
pub enum HostMessage {
    Devices {
        devices: Vec<RemoteDevice>,
    },
    Reply {
        request_id: u32,
        result: ReplyResult,
    },
    StreamFormat(StreamInfo),
    VideoFrame(VideoFrame),
    OrientationChanged {
        stream_id: u32,
        orientation: Orientation,
    },
    StreamEnded {
        stream_id: u32,
        reason: String,
    },
    Pong {
        nonce: u64,
        client_time_us: u64,
        host_time_us: u64,
    },
    Goodbye {
        reason: GoodbyeReason,
    },
    /// Advertises a foldable stream, then reports changes to its state (version 3).
    /// On a display switch it follows StreamFormat and precedes video of the new screen.
    PostureChanged {
        stream_id: u32,
        state: FoldableState,
    },
    /// A host-rendered 3D foldable shell frame and its projected screen meshes (version 4).
    FoldableModelFrame(FoldableModelFrame),
    /// Tells the client that Xcode's 3D foldable model is unavailable on this host (version 4).
    FoldableModelUnavailable {
        stream_id: u32,
    },
    /// The host's MCP server and what agents do through it (version 6).
    Agents(RemoteAgents),
    /// A device refused input the client sent (version 8).
    InputRefused {
        device_id: String,
        message: String,
    },
    /// Who holds each device, on a host that keeps one person per device (version 10).
    DeviceSessions {
        sessions: Vec<RemoteDeviceSession>,
    },
    /// A session of this client's person ended without them (version 10).
    SessionEnded(RemoteSessionEnded),
    /// What the client may hear of each device (version 11).
    DeviceSound {
        enabled: bool,
        devices: Vec<RemoteDeviceSound>,
    },
    /// A piece of the sound of the device the client listens to (version 11).
    SoundPacket(SoundPacket),
    MicrophoneAvailable {
        stream_id: u32,
        available: bool,
    },
    MicrophoneState {
        microphone_id: u32,
        active: bool,
        reason: String,
    },
    SessionLinks {
        links: std::collections::HashMap<String, String>,
    },
    /// One snapshot pairs each eligible device with its opaque hold marker (version 14).
    /// These markers grant no access and are independent of the holder's resume links.
    DeviceSessionsExact {
        sessions: Vec<RemoteDeviceSession>,
        takeover_ids: std::collections::HashMap<String, String>,
    },
    /// Version 16. Preserve the positional layout of the original Devices list.
    RegisteredDevices {
        devices: Vec<RegisteredRemoteDevice>,
    },
    /// What the devices look like (version 17), sent before the list they belong to.
    DeviceAppearances {
        devices: Vec<RemoteDeviceAppearance>,
    },
}

#[uniffi::remote(Enum)]
pub enum Rejection {
    VersionMismatch { min: u16, max: u16 },
    WrongCode,
    PairingNotOpen,
    PairingBusy,
    RateLimited { retry_after_ms: u64 },
    NotPaired,
    AuthenticationFailed,
    HostMismatch,
    ProtocolViolation,
    Unavailable,
}

#[uniffi::remote(Record)]
pub struct PairedHost {
    pub host_id: String,
    pub host_name: String,
    pub host_public_key: Vec<u8>,
}

#[uniffi::remote(Record)]
pub struct TrustedClient {
    pub client_id: String,
    pub client_name: String,
    pub public_key: Vec<u8>,
}

#[uniffi::remote(Record)]
pub struct ClientConfig {
    pub client_id: String,
    pub client_name: String,
    pub identity: KeyPair,
    pub versions: VersionRange,
}

#[uniffi::remote(Record)]
pub struct HostConfig {
    pub host_id: String,
    pub host_name: String,
    pub identity: KeyPair,
    pub versions: VersionRange,
}

#[uniffi::remote(Enum)]
pub enum ClientEvent {
    Paired(PairedHost),
    Established {
        host_id: String,
        host_name: String,
        version: u16,
    },
    Message(HostMessage),
    Rejected(Rejection),
}

#[uniffi::remote(Enum)]
pub enum HostEvent {
    ClientPaired(TrustedClient),
    Established {
        client_id: String,
        client_name: String,
        version: u16,
    },
    Message(ClientMessage),
    Rejected(Rejection),
}

#[uniffi::remote(Record)]
pub struct PairingOffer {
    pub code: String,
    pub expires_in: Duration,
}

#[uniffi::remote(Enum)]
pub enum PairingStatus {
    Closed,
    Open {
        code: String,
        expires_in: Option<Duration>,
        attempts_left: u32,
    },
    CoolingDown {
        code: String,
        retry_in: Duration,
        attempts_left: u32,
    },
    Spent,
}

#[uniffi::remote(Record)]
pub struct PairingLink {
    pub host_id: String,
    pub host_name: String,
    pub code: String,
    pub addresses: Vec<PairingAddress>,
}

#[uniffi::remote(Record)]
pub struct PairingAddress {
    pub host: String,
    pub port: u16,
}

#[uniffi::remote(Record)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[uniffi::remote(Record)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[uniffi::remote(Record)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[uniffi::remote(Record)]
pub struct FrameStatsSnapshot {
    pub fps: f64,
    pub latency_median_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub bitrate_bps: f64,
}

#[uniffi::remote(Record)]
pub struct LinkObservation {
    pub send_queue_bytes: u64,
    pub client_backlog_bytes: u64,
    pub client_dropped_frames: u32,
    pub client_latency_ms: f32,
    pub client_idle: bool,
}

// MARK: - Errors

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum RemoteProtocolError {
    /// The peer broke the protocol or the data did not decrypt; close the connection.
    #[error("{message}")]
    Protocol { message: String },
    /// The connection is closed or not ready for this call.
    #[error("{message}")]
    State { message: String },
}

impl From<ProtocolError> for RemoteProtocolError {
    fn from(error: ProtocolError) -> Self {
        let message = error.to_string();
        match error {
            ProtocolError::Closed | ProtocolError::NotEstablished => {
                RemoteProtocolError::State { message }
            }
            _ => RemoteProtocolError::Protocol { message },
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// MARK: - Connections

/// The client side of one connection.
#[derive(uniffi::Object)]
pub struct RemoteClientConnection {
    inner: Mutex<ClientConnection>,
}

#[uniffi::export]
impl RemoteClientConnection {
    /// Starts pairing with the code shown on the Mac.
    #[uniffi::constructor]
    pub fn pair(config: ClientConfig, code: String) -> Result<Arc<Self>, RemoteProtocolError> {
        Ok(Arc::new(Self {
            inner: Mutex::new(ClientConnection::pair(config, &code)?),
        }))
    }

    /// Reconnects to a Mac paired earlier.
    #[uniffi::constructor]
    pub fn connect(
        config: ClientConfig,
        host: PairedHost,
    ) -> Result<Arc<Self>, RemoteProtocolError> {
        Ok(Arc::new(Self {
            inner: Mutex::new(ClientConnection::connect(config, host)?),
        }))
    }

    pub fn receive(&self, bytes: Vec<u8>) -> Result<Vec<ClientEvent>, RemoteProtocolError> {
        Ok(locked(&self.inner).receive(&bytes)?)
    }

    pub fn send(&self, message: ClientMessage) -> Result<(), RemoteProtocolError> {
        Ok(locked(&self.inner).send(&message)?)
    }

    pub fn take_outgoing(&self) -> Vec<u8> {
        locked(&self.inner).take_outgoing()
    }

    pub fn is_established(&self) -> bool {
        locked(&self.inner).is_established()
    }

    pub fn is_closed(&self) -> bool {
        locked(&self.inner).is_closed()
    }
}

/// The host side of one connection.
#[derive(uniffi::Object)]
pub struct RemoteHostConnection {
    inner: Mutex<HostConnection>,
}

#[uniffi::export]
impl RemoteHostConnection {
    /// `trusted` is the paired-clients list when the connection arrives.
    #[uniffi::constructor]
    pub fn new(
        config: HostConfig,
        trusted: Vec<TrustedClient>,
        gate: Arc<RemotePairingGate>,
    ) -> Result<Arc<Self>, RemoteProtocolError> {
        let connection = HostConnection::new(config, trusted, Arc::clone(&gate.inner))?;
        Ok(Arc::new(Self {
            inner: Mutex::new(connection),
        }))
    }

    pub fn receive(&self, bytes: Vec<u8>) -> Result<Vec<HostEvent>, RemoteProtocolError> {
        Ok(locked(&self.inner).receive(&bytes)?)
    }

    pub fn send(&self, message: HostMessage) -> Result<(), RemoteProtocolError> {
        Ok(locked(&self.inner).send(message)?)
    }

    pub fn take_outgoing(&self) -> Vec<u8> {
        locked(&self.inner).take_outgoing()
    }

    pub fn is_established(&self) -> bool {
        locked(&self.inner).is_established()
    }

    pub fn is_closed(&self) -> bool {
        locked(&self.inner).is_closed()
    }

    pub fn client_id(&self) -> Option<String> {
        locked(&self.inner).client_id().map(str::to_owned)
    }

    /// Which opening of the pairing gate the client paired through, once it has (see
    /// `RemotePairingGate::generation`).
    pub fn paired_generation(&self) -> Option<u64> {
        locked(&self.inner).paired_generation()
    }
}

/// The host's pairing window, shared by every connection.
#[derive(uniffi::Object, Default)]
pub struct RemotePairingGate {
    inner: Arc<PairingGate>,
}

#[uniffi::export]
impl RemotePairingGate {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Opens pairing with a fresh code, replacing any earlier one.
    pub fn open(&self) -> PairingOffer {
        self.inner.open()
    }

    pub fn open_for_minutes(&self, minutes: u32) -> PairingOffer {
        self.inner.open_for(
            std::time::Instant::now(),
            std::time::Duration::from_secs(u64::from(minutes) * 60),
        )
    }

    pub fn open_session(&self) -> String {
        self.inner.open_session()
    }

    pub fn close(&self) {
        self.inner.close()
    }

    /// Which opening the current code belongs to; every opening starts a new one. Read it under
    /// the same lock as the opening when several threads open the gate.
    pub fn generation(&self) -> u64 {
        self.inner.generation()
    }

    pub fn status(&self) -> PairingStatus {
        self.inner.status()
    }
}

// MARK: - Measurement

#[derive(uniffi::Object, Default)]
pub struct RemoteClockSync {
    inner: Mutex<ClockSync>,
}

#[uniffi::export]
impl RemoteClockSync {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn record(&self, sent_us: u64, host_us: u64, received_us: u64) {
        locked(&self.inner).record(sent_us, host_us, received_us)
    }

    pub fn offset_us(&self) -> Option<i64> {
        locked(&self.inner).offset_us()
    }

    pub fn round_trip_us(&self) -> Option<u64> {
        locked(&self.inner).round_trip_us()
    }

    pub fn to_client_time(&self, host_us: u64) -> Option<u64> {
        locked(&self.inner).to_client_time(host_us)
    }
}

#[derive(uniffi::Object, Default)]
pub struct RemoteFrameStats {
    inner: Mutex<FrameStats>,
}

#[uniffi::export]
impl RemoteFrameStats {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn record_frame(&self, displayed_us: u64, latency_us: Option<u64>, size_bytes: u64) {
        locked(&self.inner).record_frame(displayed_us, latency_us, size_bytes)
    }

    pub fn snapshot(&self, now_us: u64) -> FrameStatsSnapshot {
        locked(&self.inner).snapshot(now_us)
    }
}

#[derive(uniffi::Object)]
pub struct RemoteBitrateController {
    inner: Mutex<BitrateController>,
}

#[uniffi::export]
impl RemoteBitrateController {
    #[uniffi::constructor]
    pub fn new(width: u32, height: u32, fps: u32) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(BitrateController::new(width, height, fps)),
        })
    }

    pub fn bitrate_bps(&self) -> u32 {
        locked(&self.inner).bitrate_bps()
    }

    pub fn set_ceiling(&self, bitrate_bps: u32) {
        locked(&self.inner).set_ceiling(bitrate_bps);
    }

    /// Starts from `bitrate_bps` instead of the guess from the picture size: what another
    /// stream over the same link got to.
    pub fn start_at(&self, bitrate_bps: u32) {
        locked(&self.inner).start_at(bitrate_bps);
    }

    /// The most bytes the host should let wait in its send queue; more counts as congestion.
    pub fn queue_limit_bytes(&self) -> u64 {
        locked(&self.inner).queue_limit_bytes()
    }

    /// Follows the frames on their way to a client that acknowledges them (version 18).
    pub fn follow_acknowledgements(&self) {
        locked(&self.inner).follow_acknowledgements();
    }

    /// A frame of `bytes` goes to the client now.
    pub fn sent(&self, sequence: u64, bytes: u64, now_us: u64) {
        locked(&self.inner).sent(sequence, bytes, now_us);
    }

    /// The client has every frame up to `sequence`. The new target when it changed.
    pub fn acknowledged(&self, sequence: u64, now_us: u64) -> Option<u32> {
        locked(&self.inner).acknowledged(sequence, now_us)
    }

    /// Whether another frame would only wait behind those on their way to the client.
    pub fn holds_frames(&self, now_us: u64) -> bool {
        locked(&self.inner).holds_frames(now_us)
    }

    /// The new target when it changed.
    pub fn observe(&self, now_us: u64, observation: LinkObservation) -> Option<u32> {
        locked(&self.inner).observe(now_us, observation)
    }
}

// MARK: - Functions

#[uniffi::export]
pub fn remote_protocol_versions() -> VersionRange {
    VersionRange::CURRENT
}

#[uniffi::export]
pub fn remote_generate_keypair() -> KeyPair {
    generate_keypair()
}

#[uniffi::export]
pub fn remote_fingerprint(public_key: Vec<u8>) -> String {
    fingerprint(&public_key)
}

#[uniffi::export]
pub fn remote_random_id() -> String {
    crypto::random_id()
}

/// Keeps the digits of a typed code.
#[uniffi::export]
pub fn remote_normalize_code(input: String) -> String {
    pairing::normalize_code(&input)
}

#[uniffi::export]
pub fn remote_pairing_uri(link: PairingLink) -> String {
    link.to_uri()
}

#[uniffi::export]
pub fn remote_parse_pairing_uri(uri: String) -> Option<PairingLink> {
    PairingLink::parse(&uri)
}

#[uniffi::export]
pub fn remote_is_local_network_address(address: String) -> bool {
    network::is_local_network_address(&address)
}

/// Whether `address` is in one of Tailscale's ranges (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`).
#[uniffi::export]
pub fn remote_is_tailscale_address(address: String) -> bool {
    network::is_tailscale_address(&address)
}

/// `host` and `port` as a pairing link carries them, or nil when the host is not a DNS name or an
/// IP address or the port is 0.
#[uniffi::export]
pub fn remote_pairing_address(host: String, port: u16) -> Option<PairingAddress> {
    PairingAddress::new(&host, port)
}

/// `host:port`, with an IPv6 address in brackets, as a person would type it.
#[uniffi::export]
pub fn remote_pairing_address_text(address: PairingAddress) -> String {
    address.text()
}

/// The most addresses a pairing link carries; a longer list is cut when the link is made or read.
#[uniffi::export]
pub fn remote_max_pairing_addresses() -> u32 {
    tether_remote::pairing::MAX_PAIRING_ADDRESSES as u32
}

#[uniffi::export]
pub fn remote_rejection_message(rejection: Rejection) -> String {
    rejection.to_string()
}

#[uniffi::export]
pub fn mirror_upright_size(native: Size, orientation: Orientation) -> Size {
    geometry::upright_size(native, orientation)
}

#[uniffi::export]
pub fn mirror_aspect_fit(content: Size, container: Size) -> Rect {
    geometry::aspect_fit(content, container)
}

/// A point in a view showing the device upright and aspect-fitted, as normalised native
/// coordinates; nil when the view has no size.
#[uniffi::export]
pub fn mirror_view_to_native(
    point: Point,
    view: Size,
    native: Size,
    orientation: Orientation,
) -> Option<Point> {
    geometry::view_to_native(point, view, native, orientation)
}

#[uniffi::export]
pub fn mirror_view_point_is_on_picture(
    point: Point,
    view: Size,
    native: Size,
    orientation: Orientation,
) -> bool {
    geometry::view_point_is_on_picture(point, view, native, orientation)
}

#[uniffi::export]
pub fn mirror_native_to_upright(native: Point, orientation: Orientation) -> Point {
    geometry::native_to_upright(native, orientation)
}

#[uniffi::export]
pub fn mirror_quarter_turns_to_upright(orientation: Orientation) -> u8 {
    orientation.quarter_turns_to_upright()
}

#[uniffi::export]
pub fn mirror_rotated_left(orientation: Orientation) -> Orientation {
    orientation.rotated_left()
}

#[uniffi::export]
pub fn mirror_rotated_right(orientation: Orientation) -> Orientation {
    orientation.rotated_right()
}
