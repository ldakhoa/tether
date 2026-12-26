//! What client and host say to each other once a session is established.
//!
//! Messages are encoded with `postcard`. Enum variants are identified by position, so variants
//! are only ever appended, and a peer must never receive one it does not know: postcard cannot
//! skip it, and a message that does not decode ends the session. Version 2 appended the tool
//! messages ([`ClientMessage::ListTools`], [`ClientMessage::CallTool`] and the replies
//! [`ReplyResult::Tools`] and [`ReplyResult::Tool`]); a client sends them only once a session
//! has settled on version 2 or later, and a host sends the new replies only in answer to them.
//! Version 3 advertises the foldable capability through a stream's first
//! [`HostMessage::PostureChanged`]. This keeps the original stream record readable by older peers.
//! Version 6 appended [`ClientMessage::SubscribeAgents`] and [`HostMessage::Agents`]: what agents
//! do through the host's MCP server, for a browser's Agent tab.
//! Version 7 appended [`FoldableModelFrame::presentation_micros`], the time to show a 3D shell at.
//! Version 8 appended [`HostMessage::InputRefused`]: why a device did not take a touch, a key or
//! a button, since input messages carry no request to answer.
//! Version 9 appended [`ClientMessage::AppUploadChunk`] and [`ClientMessage::CancelAppUpload`]:
//! an app file a browser sends for the host to install.
//! Version 10 appended device sessions, on a host that keeps one person per device:
//! [`ClientMessage::ShowDevices`], [`ClientMessage::EndSession`] and [`ClientMessage::TakeOver`],
//! and [`HostMessage::DeviceSessions`] and [`HostMessage::SessionEnded`]. An older client is
//! refused a device someone else holds through the replies and [`HostMessage::InputRefused`] it
//! already knows.
//!
//! Coordinates: touches carry **normalised native display coordinates**, 0…1 across the device's
//! framebuffer in its native (portrait) orientation, origin top-left. The host multiplies by the
//! display's size in points; the client turns what the person touched into this space with
//! [`crate::geometry`], whatever the orientation and however the picture is scaled.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    Simulator,
    Emulator,
    Physical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DevicePlatform {
    Ios,
    IpadOs,
    WatchOs,
    TvOs,
    VisionOs,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceState {
    Shutdown,
    Booting,
    Booted,
    ShuttingDown,
    Unavailable,
}

/// How the device is held. Same meaning as `TetherCore.DeviceOrientation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Orientation {
    Portrait,
    /// A quarter turn counter-clockwise: the device's top edge points left.
    LandscapeLeft,
    PortraitUpsideDown,
    /// A quarter turn clockwise: the device's top edge points right.
    LandscapeRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HardwareButton {
    Home,
    Lock,
    VolumeUp,
    VolumeDown,
    Siri,
    AppSwitcher,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TouchPhase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

/// One finger. `finger` stays the same from `Began` to `Ended`; 0 is the first finger down.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TouchPoint {
    pub finger: u8,
    pub phase: TouchPhase,
    /// Normalised native coordinates, 0…1.
    pub x: f32,
    pub y: f32,
}

/// A key on a USB HID keyboard (usage page 7) with modifiers held: bit 0 shift, 1 control,
/// 2 option, 3 command (as `TetherCore.KeyModifiers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPress {
    pub usage: u16,
    pub modifiers: u8,
}

/// What a session on a running device can do. Sent when a stream starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeviceCapabilities {
    pub touch: bool,
    pub multi_touch: bool,
    pub keyboard: bool,
    pub buttons: bool,
    pub rotation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Posture {
    Closed,
    HalfOpen,
    Open,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum FoldTarget {
    Posture(Posture),
    /// Degrees from 0 (closed) to 180 (flat).
    HingeAngle(f64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

/// Colour variant of the host-rendered 3D foldable model (version 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Appearance {
    Dark,
    Light,
}

/// Which display of a foldable a 3D frame or mesh describes (version 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FoldableDisplayKind {
    Cover,
    Inner,
}

/// One screen panel's projected grid for WebGL warping and touch unprojection (version 4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldableScreenMesh {
    /// Grid column coordinates in flat canvas points (length `cols`).
    pub xs: Vec<f32>,
    /// Grid row coordinates in flat canvas points (length `rows`).
    pub ys: Vec<f32>,
    /// Inclusive index range of the screen itself within `xs` and `ys`.
    pub screen_col_start: u16,
    pub screen_col_end: u16,
    pub screen_row_start: u16,
    pub screen_row_end: u16,
    /// Flat screen rectangle inside the flat canvas, in canvas points.
    pub screen_x: f32,
    pub screen_y: f32,
    pub screen_width: f32,
    pub screen_height: f32,
    /// Projected view coordinates for every grid vertex, row by row (`x0, y0, ...`).
    pub points: Vec<f32>,
    /// Depth from the camera for every grid vertex, row by row.
    pub depths: Vec<f32>,
    /// Convex hull of the panel's rounded outline in 0…1 native picture coordinates (`u0, v0, ...`).
    pub outline: Vec<f32>,
    /// Native display size in points that this mesh corresponds to.
    pub display_width: f32,
    pub display_height: f32,
}

/// One clickable hardware button projected onto the 3D view (version 4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldableButtonRegion {
    pub button: HardwareButton,
    /// Convex hull vertices in view points (`x0, y0, ...`).
    pub outline: Vec<f32>,
    pub centre_x: f32,
    pub centre_y: f32,
    pub depth: f32,
}

/// One RealityKit-rendered 3D shell frame and matching screen projection meshes (version 4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldableModelFrame {
    pub stream_id: u32,
    pub sequence: u64,
    pub active_display: FoldableDisplayKind,
    /// True while the open device is unfolding ahead of the inner display lighting up.
    pub previewing_opening: bool,
    /// Current spring-eased hinge angle in degrees (0…180).
    pub hinge_angle: f32,
    /// True once every spring (hinge, orientation, framing, buttons) has settled.
    pub settled: bool,
    /// Stage size this frame was laid out for, in CSS points.
    pub view_width: f32,
    pub view_height: f32,
    /// Cropped transparent-hole shell PNG in sRGB.
    #[serde(with = "serde_bytes")]
    pub shell_png: Vec<u8>,
    /// Where `shell_png` sits in view points.
    pub shell_x: f32,
    pub shell_y: f32,
    pub shell_width: f32,
    pub shell_height: f32,
    /// Projected screen meshes: index 0 is the active display, optional index 1 is the leaving
    /// display while its half turns away. Stored in a `Vec` to keep `HostMessage` compact.
    pub meshes: Vec<FoldableScreenMesh>,
    /// Projected hardware buttons on the 3D body.
    pub buttons: Vec<FoldableButtonRegion>,
    /// When to show this frame (version 7): microseconds on the host's animation clock, which
    /// advances in fixed steps while the shell moves and keeps running across retargets. A client
    /// anchors the clock to its own refresh clock at the first moving frame after rest and shows
    /// each shell when its time comes, so the motion plays at an even pace however unevenly the
    /// frames arrive. Times never go backwards within a stream. `None` from an older host: show
    /// the frame when it arrives.
    ///
    /// It is the last field of the last message field so a version 4 to 6 peer, which decodes
    /// only the fields it knows, ignores it.
    pub presentation_micros: Option<u64>,
}

/// A device and one continuous registration. This value conveys no permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredRemoteDevice {
    pub device: RemoteDevice,
    pub registration_id: String,
}

/// What the host knows of a device's looks beyond its marketing name (version 17), for a client
/// that draws the device around its picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDeviceAppearance {
    pub device_id: String,
    /// The hardware's identifier, e.g. "iPhone18,1".
    pub model_identifier: Option<String>,
    /// The finish of the housing as the device reports it: an index into its model's finishes
    /// ("8"), or a colour as six hexadecimal digits on an older model.
    pub enclosure_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub platform: DevicePlatform,
    /// As the platform reports it, e.g. "26.3".
    pub os_version: String,
    /// Marketing name, e.g. "iPhone 17 Pro".
    pub model_name: String,
    pub state: DeviceState,
    /// Short reason when `state` is `Unavailable`.
    pub unavailability_reason: Option<String>,
    /// True when the host can boot and shut this device down (simulators, emulators).
    pub can_boot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VideoCodec {
    /// H.264, AVCC framing (4-byte big-endian NAL lengths).
    H264,
    /// HEVC, AVCC framing.
    Hevc,
    /// Motion JPEG, one self-contained JPEG per frame (version 5).
    Mjpeg,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamRequest {
    pub device_id: String,
    /// Upper bound on frames per second, 1…60.
    pub max_fps: u8,
    /// Upper bound on the longer side of the video in pixels; 0 means native resolution.
    pub max_long_side: u32,
    /// Codecs the client can decode, preferred first.
    pub codecs: Vec<VideoCodec>,
}

/// The format of a stream. Sent when it starts and again whenever it changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub stream_id: u32,
    pub device_id: String,
    pub codec: VideoCodec,
    /// Encoded picture size in pixels, in the native orientation.
    pub width: u32,
    pub height: u32,
    /// The display's size in points, native orientation.
    pub point_width: f32,
    pub point_height: f32,
    pub orientation: Orientation,
    pub capabilities: DeviceCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFrame {
    pub stream_id: u32,
    /// Increases by one per encoded frame of this stream.
    pub sequence: u64,
    /// When the host captured the picture, host clock, microseconds.
    pub capture_time_us: u64,
    pub keyframe: bool,
    /// Parameter sets (SPS/PPS, plus VPS for HEVC) on H.264 and HEVC keyframes; empty otherwise.
    pub parameter_sets: Vec<Vec<u8>>,
    /// For H.264 and HEVC, NAL units with 4-byte big-endian lengths. For MJPEG, one JPEG image.
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// What the client tells the host about how video is arriving, about once a second.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StreamFeedback {
    pub stream_id: u32,
    pub frames_received: u32,
    pub frames_dropped: u32,
    /// Median of capture-to-display time over the interval, milliseconds; 0 when unknown.
    pub latency_ms: f32,
    /// Bytes the client has received but not yet processed.
    pub backlog_bytes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    DeviceNotFound,
    NotBooted,
    Unsupported,
    Failed,
    Busy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteError {
    pub code: ErrorCode,
    /// User-facing, from the host.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ReplyResult {
    Done,
    StreamStarted(StreamInfo),
    Screenshot {
        #[serde(with = "serde_bytes")]
        png: Vec<u8>,
        /// Upright orientation of the picture; the PNG itself is already turned upright.
        orientation: Orientation,
    },
    Failed(RemoteError),
    /// Answers [`ClientMessage::ListTools`] (version 2).
    Tools {
        tools: Vec<RemoteTool>,
    },
    /// Answers [`ClientMessage::CallTool`] (version 2).
    Tool(ToolResult),
}

/// A tool the host lets this client call (version 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteTool {
    /// The name to call it by, e.g. `describe_ui`.
    pub name: String,
    /// A short title for people, e.g. "Describe the screen".
    pub title: String,
}

/// A picture a tool returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolImage {
    pub mime_type: String,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// What a tool call produced (version 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    /// The tool's text output: JSON for tools asked for JSON, prose or lines otherwise.
    pub text: String,
    pub images: Vec<ToolImage>,
    /// The tool ran and reported a failure in `text` (the device refused, the app is missing).
    pub is_error: bool,
    /// The host cut `text` or dropped images to keep the reply within its limits; `text` ends
    /// with a line saying so.
    pub truncated: bool,
}

/// The host's MCP server, as its Agent tab and MCP pill show it (version 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteAgentServerStatus {
    /// Off: agents cannot connect.
    Stopped,
    /// Listening; `agents` are connected now.
    Running { agents: u32 },
    /// It could not start or stopped with an error. User-facing, from the host.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAgentServer {
    pub status: RemoteAgentServerStatus,
    /// The socket agents connect to, with the home folder shortened to `~`, as the Mac shows it.
    pub address: Option<String>,
}

/// How one tool call ended, or that it is still running (version 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteActivityOutcome {
    Running,
    Succeeded,
    /// User-facing, as the Mac's Activity list shows it.
    Failed(String),
    /// The person refused the approval prompt.
    Denied,
}

/// One tool call an agent (or a paired browser) made, with what the Mac's Activity list shows of
/// it and nothing more: never the call's arguments or its client (version 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteActivity {
    /// The same for the call's running and finished updates.
    pub id: String,
    /// The tool's name, e.g. `tap`.
    pub tool: String,
    /// The line the Mac shows, e.g. `Tap "Sign In" at (201, 295)`.
    pub summary: String,
    pub device_id: Option<String>,
    /// Milliseconds since the Unix epoch, on the host's clock.
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub outcome: RemoteActivityOutcome,
    /// This client made the call (a browser's own Tools panel), not an agent.
    pub by_this_client: bool,
}

/// How to connect one kind of agent to this host's MCP server (version 6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAgentSetup {
    /// The agent, e.g. "Claude Code", or "Other clients".
    pub client: String,
    /// A command to run, or the configuration to add.
    pub snippet: String,
    /// Where the snippet goes, as one sentence.
    pub hint: String,
}

/// What the host tells a client that sent [`ClientMessage::SubscribeAgents`] (version 6): first
/// everything, with `replaces` set, then each change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAgents {
    pub server: RemoteAgentServer,
    /// The devices an agent is acting on now or acted on in the last few seconds. Calls a paired
    /// client made do not count.
    pub driving: Vec<String>,
    /// True: `activity` is the host's recent list, newest first, and replaces what the client
    /// holds. False: each entry is new, or replaces the entry with its `id`.
    pub replaces: bool,
    pub activity: Vec<RemoteActivity>,
    /// Sent with the first message only: how to connect an agent to this host.
    pub setup: Vec<RemoteAgentSetup>,
}

/// Who holds a device, as one client is told (version 10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteSessionHolder {
    /// The person this client belongs to, from this or another of their browsers.
    You,
    /// Someone else: a fleet member by the name the hub gave, or someone who paired at the Mac by
    /// the name of their pairing.
    Person { name: String },
    /// An agent, through the host's MCP server or the `tether` command. A host leaves `name` out;
    /// it is there for telling agents apart later.
    Agent { name: Option<String> },
}

/// One device's session (version 10). A device without one is free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDeviceSession {
    pub device_id: String,
    pub holder: RemoteSessionHolder,
    /// When the session started or was taken over: milliseconds since 1970 on the host's clock.
    pub since_ms: u64,
    /// Set while the session waits for its person to come back: how many milliseconds it had
    /// left when the host sent this. Anyone may take the device over meanwhile.
    pub waiting_ms_left: Option<u64>,
}

/// Why a session ended without its person (version 10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteSessionEndReason {
    /// Someone took the device over while the session waited.
    TakenOver { by: String },
    /// The person was away longer than the grace period.
    Expired,
    /// The pairing was removed, or the person's place in the fleet.
    Revoked,
    /// Tether on the Mac stopped.
    Stopped,
}

/// A session of this client's person that ended while they were away (version 10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSessionEnded {
    pub device_id: String,
    pub device_name: String,
    pub reason: RemoteSessionEndReason,
    /// When it ended: milliseconds since 1970 on the host's clock.
    pub at_ms: u64,
}

/// How a device's sound is compressed (version 11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCodec {
    /// Opus packets of 20 ms, as WebCodecs' `opus` decoder takes them.
    Opus,
}

/// Whether this client can hear a device, and why not (version 11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoundStatus {
    /// It can be heard: nothing is captured or sent until the client listens.
    Available,
    /// It plays to this client: [`HostMessage::SoundPacket`]s follow while the device makes
    /// sound, none while it is silent.
    Playing {
        codec: AudioCodec,
        sample_rate: u32,
        channels: u8,
    },
    /// This kind of device gives no sound to Tether, or this one cannot right now; the reason says
    /// why, for people.
    Unavailable { reason: String },
    /// Someone else has the device on a host that keeps one person per device: only they hear it.
    HeldByOther,
    /// macOS has not let Tether record the device's sound; the reason says how to allow it.
    PermissionMissing { reason: String },
}

/// What one client may hear of one device (version 11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDeviceSound {
    pub device_id: String,
    pub status: SoundStatus,
}

/// A piece of a device's sound (version 11): one compressed packet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundPacket {
    pub device_id: String,
    /// Increases by one per packet of this device's sound to this client; a gap is a packet the
    /// host dropped.
    pub sequence: u64,
    /// When the host captured the packet's first sample: host clock, microseconds, the clock of
    /// [`VideoFrame::capture_time_us`].
    pub capture_time_us: u64,
    /// Samples per channel the packet decodes to.
    pub frames: u32,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoodbyeReason {
    /// The person turned remote control off on the Mac, or the app quit.
    ServerStopping,
    /// The person removed this device from the Mac's paired devices.
    Revoked,
    /// The client is going away.
    ClientLeaving,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientMessage {
    /// Asks for `HostMessage::Devices` now and after every change.
    SubscribeDevices,
    Boot {
        request_id: u32,
        device_id: String,
    },
    Shutdown {
        request_id: u32,
        device_id: String,
    },
    /// Replied to with `ReplyResult::StreamStarted`, then `VideoFrame`s.
    StartStream {
        request_id: u32,
        request: StreamRequest,
    },
    StopStream {
        stream_id: u32,
    },
    /// The next frame will be a keyframe (after packet loss on the client, or a decoder reset).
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
    /// Replied to with `ReplyResult::Screenshot`.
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
    /// Asks which tools this client may call; replied to with [`ReplyResult::Tools`] (version 2).
    ListTools {
        request_id: u32,
    },
    /// Calls a tool on a device; replied to with [`ReplyResult::Tool`] or
    /// [`ReplyResult::Failed`] (version 2). Video and input keep flowing while it runs.
    CallTool {
        request_id: u32,
        /// Empty for a tool that acts on the Mac rather than a device (making a simulator).
        device_id: String,
        /// One of the names [`ReplyResult::Tools`] listed.
        tool: String,
        /// A JSON object with the tool's arguments; `{}` for none.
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
    /// Asks for [`HostMessage::Agents`] now and after every change (version 6).
    SubscribeAgents,
    /// One chunk of an app file a browser sends for the host to install (version 9), with the
    /// file's name, which the host shows the person it asks. Offset zero starts a new upload.
    /// Each chunk gets `Done` or `Failed`. The last chunk gets its reply once the app is
    /// installed, or the install was refused or failed, which waits for that person.
    AppUploadChunk {
        request_id: u32,
        device_id: String,
        file_name: String,
        offset: u32,
        total_bytes: u32,
        data: Vec<u8>,
    },
    /// Gives up the app upload to a device (version 9), also while the host still asks whether
    /// to install it. It has no reply of its own: a request still waiting on the upload gets
    /// `Failed`, or `Done` when the app was already being installed and that succeeded.
    CancelAppUpload {
        device_id: String,
    },
    /// The devices the client shows now, replacing the set it sent before (version 10). On a
    /// host that keeps one person per device, a free device in it becomes this person's, and a
    /// device of theirs that none of their connections shows any more waits for them for the
    /// grace period. A host that keeps no sessions ignores it.
    ShowDevices {
        device_ids: Vec<String>,
    },
    /// Ends this person's session on a device, so it is free at once (version 10). Replied to with
    /// `Done` or `Failed`.
    EndSession {
        request_id: u32,
        device_id: String,
    },
    /// Legacy request (version 10). Current hosts must refuse this because it identifies
    /// only a device. Never downgrade a `TakeOverExact` request to this variant.
    TakeOver {
        request_id: u32,
        device_id: String,
    },
    /// The one device whose sound this client wants, or none (version 11). The first one also
    /// asks for [`HostMessage::DeviceSound`] now and after every change; a host sends neither
    /// that nor sound to a client that never sent it. A new one replaces the last.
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
        #[serde(with = "serde_bytes")]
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
    /// The client has this video frame and all before it (version 18). It goes out as the frame
    /// comes in, before the frame is decoded: the host reads from it what is still on its way and
    /// what the link carries. [`crate::ClientConnection`] sends it.
    VideoAck {
        stream_id: u32,
        sequence: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HostMessage {
    Devices {
        devices: Vec<RemoteDevice>,
    },
    Reply {
        request_id: u32,
        result: ReplyResult,
    },
    /// The stream's format changed (a new surface size); later frames use it.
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
    /// A device refused input the client sent: touches, a key, text or a button (version 8).
    /// Input has no reply, so this is how a person learns why nothing happened. The host sends
    /// it once for a reason, not once per touch of a gesture, and again only after the device
    /// took input or gave another reason.
    InputRefused {
        device_id: String,
        message: String,
    },
    /// Who holds each device (version 10), sent after `Devices` on a host that keeps one person
    /// per device, and again after every change. A device missing from it is free. A host that
    /// keeps no sessions never sends it.
    DeviceSessions {
        sessions: Vec<RemoteDeviceSession>,
    },
    /// A session of this client's person ended without them (version 10). Sent once, to the
    /// connections the person has when it ends, or to the first one after.
    SessionEnded(RemoteSessionEnded),
    /// What this client may hear of each device (version 11), sent only to a client that has sent
    /// [`ClientMessage::Listen`], and again after every change. `enabled` is false while the
    /// host's sound switch is off; `devices` is then empty.
    DeviceSound {
        enabled: bool,
        devices: Vec<RemoteDeviceSound>,
    },
    /// A piece of the sound of the device the client listens to (version 11). The host sends it
    /// only while the connection keeps up: under load it drops sound before it delays a frame.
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
    /// What the devices look like (version 17), sent before the list of devices they belong to and
    /// again when it changes. It covers the devices the host knows more of than the list says; the
    /// client draws any other device by its name.
    DeviceAppearances {
        devices: Vec<RemoteDeviceAppearance>,
    },
}

impl ClientMessage {
    /// The first protocol version that has this message.
    pub fn min_version(&self) -> u16 {
        match self {
            ClientMessage::StartStream { request, .. }
                if request.codecs.contains(&VideoCodec::Mjpeg) =>
            {
                5
            }
            ClientMessage::VideoAck { .. } => 18,
            ClientMessage::ShowDeviceViews { .. } | ClientMessage::PreviewStream { .. } => 15,
            ClientMessage::TakeOverExact { .. } => 14,
            ClientMessage::ResumeSession { .. } => 13,
            ClientMessage::Microphone { .. } | ClientMessage::MicrophonePacket { .. } => 12,
            ClientMessage::Listen { .. } => 11,
            ClientMessage::ShowDevices { .. }
            | ClientMessage::EndSession { .. }
            | ClientMessage::TakeOver { .. } => 10,
            ClientMessage::AppUploadChunk { .. } | ClientMessage::CancelAppUpload { .. } => 9,
            ClientMessage::SubscribeAgents => 6,
            ClientMessage::MediaUploadChunk { .. } => 5,
            ClientMessage::ConfigureFoldableModel { .. }
            | ClientMessage::FoldableModelAck { .. } => 4,
            ClientMessage::SetPosture { .. } | ClientMessage::FoldableTouches { .. } => 3,
            ClientMessage::ListTools { .. } | ClientMessage::CallTool { .. } => 2,
            _ => 1,
        }
    }
}

impl HostMessage {
    /// The first protocol version that has this message.
    pub fn min_version(&self) -> u16 {
        match self {
            HostMessage::DeviceAppearances { .. } => 17,
            HostMessage::RegisteredDevices { .. } => 16,
            HostMessage::DeviceSessionsExact { .. } => 14,
            HostMessage::SessionLinks { .. } => 13,
            HostMessage::MicrophoneAvailable { .. } | HostMessage::MicrophoneState { .. } => 12,
            HostMessage::DeviceSound { .. } | HostMessage::SoundPacket(_) => 11,
            HostMessage::DeviceSessions { .. } | HostMessage::SessionEnded(_) => 10,
            HostMessage::InputRefused { .. } => 8,
            HostMessage::Agents(_) => 6,
            HostMessage::StreamFormat(info)
            | HostMessage::Reply {
                result: ReplyResult::StreamStarted(info),
                ..
            } if info.codec == VideoCodec::Mjpeg => 5,
            HostMessage::FoldableModelFrame(_) | HostMessage::FoldableModelUnavailable { .. } => 4,
            HostMessage::PostureChanged { .. } => 3,
            HostMessage::Reply {
                result: ReplyResult::Tools { .. } | ReplyResult::Tool(_),
                ..
            } => 2,
            _ => 1,
        }
    }
}

/// The client's first frame, after the fixed version prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ClientHelloBody {
    pub client_id: String,
    pub client_name: String,
    pub intent: ClientIntent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ClientIntent {
    /// First contact: the SPAKE2 message made from the code on the Mac's screen.
    Pair { spake: Vec<u8> },
    /// A paired client coming back; it expects this host.
    Connect { host_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerHelloBody {
    pub version: u16,
    pub host_id: String,
    pub host_name: String,
    pub reply: ServerReply,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ServerReply {
    Pair { spake: Vec<u8> },
    Connect,
}

/// What travels inside the encrypted session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum HostEnvelope {
    /// The host's first session message: proof it completed the handshake.
    Welcome,
    Message(HostMessage),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_codecs_keep_their_wire_indices() {
        for (codec, index) in [
            (VideoCodec::H264, 0),
            (VideoCodec::Hevc, 1),
            (VideoCodec::Mjpeg, 2),
        ] {
            assert_eq!(postcard::to_allocvec(&codec).unwrap(), vec![index]);
            assert_eq!(postcard::from_bytes::<VideoCodec>(&[index]).unwrap(), codec);
        }
    }

    #[test]
    fn older_peers_read_a_model_frame_with_a_presentation_time() {
        // The frame as versions 4 to 6 declare it, without `presentation_micros`.
        #[derive(Debug, PartialEq, Deserialize)]
        #[allow(dead_code)] // Only decoded, to show the bytes still read.
        struct FrameBeforeVersion7 {
            stream_id: u32,
            sequence: u64,
            active_display: FoldableDisplayKind,
            previewing_opening: bool,
            hinge_angle: f32,
            settled: bool,
            view_width: f32,
            view_height: f32,
            #[serde(with = "serde_bytes")]
            shell_png: Vec<u8>,
            shell_x: f32,
            shell_y: f32,
            shell_width: f32,
            shell_height: f32,
            meshes: Vec<FoldableScreenMesh>,
            buttons: Vec<FoldableButtonRegion>,
        }
        #[derive(Debug, PartialEq, Deserialize)]
        enum EnvelopeBeforeVersion7 {
            Frame(FrameBeforeVersion7),
        }
        #[derive(Serialize)]
        enum Envelope {
            Frame(FoldableModelFrame),
        }

        let frame = FoldableModelFrame {
            stream_id: 3,
            sequence: 41,
            active_display: FoldableDisplayKind::Inner,
            previewing_opening: false,
            hinge_angle: 90.5,
            settled: false,
            view_width: 800.0,
            view_height: 600.0,
            shell_png: vec![0x89, 0x50, 0x4E, 0x47],
            shell_x: 1.0,
            shell_y: 2.0,
            shell_width: 300.0,
            shell_height: 400.0,
            meshes: vec![],
            buttons: vec![FoldableButtonRegion {
                button: HardwareButton::Lock,
                outline: vec![0.0, 1.0, 2.0],
                centre_x: 1.0,
                centre_y: 2.0,
                depth: 0.5,
            }],
            presentation_micros: Some(123_456_789),
        };
        let bytes = postcard::to_allocvec(&Envelope::Frame(frame.clone())).unwrap();
        let EnvelopeBeforeVersion7::Frame(old) = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(old.sequence, 41);
        assert_eq!(old.shell_png, frame.shell_png);
        assert_eq!(old.buttons, frame.buttons);

        let message = HostMessage::FoldableModelFrame(frame);
        let bytes = postcard::to_allocvec(&message).unwrap();
        assert_eq!(
            postcard::from_bytes::<HostMessage>(&bytes).unwrap(),
            message
        );
        assert_eq!(message.min_version(), 4);
    }

    #[test]
    fn video_frames_encode_compactly() {
        let frame = HostMessage::VideoFrame(VideoFrame {
            stream_id: 1,
            sequence: 9,
            capture_time_us: 1_000_000,
            keyframe: false,
            parameter_sets: vec![],
            data: vec![0xAB; 20_000],
        });
        let bytes = postcard::to_allocvec(&frame).unwrap();
        assert!(bytes.len() < 20_000 + 32, "{} bytes", bytes.len());
        assert_eq!(postcard::from_bytes::<HostMessage>(&bytes).unwrap(), frame);
    }

    #[test]
    fn client_messages_round_trip() {
        let messages = vec![
            ClientMessage::SubscribeDevices,
            ClientMessage::Touches {
                device_id: "A".into(),
                touches: vec![
                    TouchPoint {
                        finger: 0,
                        phase: TouchPhase::Began,
                        x: 0.25,
                        y: 0.5,
                    },
                    TouchPoint {
                        finger: 1,
                        phase: TouchPhase::Moved,
                        x: 0.75,
                        y: 0.5,
                    },
                ],
            },
            ClientMessage::Text {
                device_id: "A".into(),
                text: "héllo 👋".into(),
            },
            ClientMessage::Key {
                device_id: "A".into(),
                key: KeyPress {
                    usage: 0x2A,
                    modifiers: 0,
                },
            },
            ClientMessage::Button {
                device_id: "A".into(),
                button: HardwareButton::Home,
            },
        ];
        for message in messages {
            let bytes = postcard::to_allocvec(&message).unwrap();
            assert_eq!(
                postcard::from_bytes::<ClientMessage>(&bytes).unwrap(),
                message
            );
        }
    }

    #[test]
    fn media_chunk_round_trips_on_version_five() {
        let message = ClientMessage::MediaUploadChunk {
            request_id: 1,
            device_id: "A".into(),
            file_extension: "png".into(),
            offset: 0,
            total_bytes: 3,
            data: vec![0, 128, 255],
        };
        assert_eq!(message.min_version(), 5);
        let bytes = postcard::to_allocvec(&message).unwrap();
        assert_eq!(
            postcard::from_bytes::<ClientMessage>(&bytes).unwrap(),
            message
        );
    }

    #[test]
    fn app_upload_messages_round_trip_after_every_older_variant() {
        let messages = [
            (
                ClientMessage::AppUploadChunk {
                    request_id: 1,
                    device_id: "A".into(),
                    file_name: "Sample App.apk".into(),
                    offset: 0,
                    total_bytes: 3,
                    data: vec![0, 128, 255],
                },
                23,
            ),
            (
                ClientMessage::CancelAppUpload {
                    device_id: "A".into(),
                },
                24,
            ),
        ];
        for (message, index) in messages {
            assert_eq!(message.min_version(), 9);
            let bytes = postcard::to_allocvec(&message).unwrap();
            assert_eq!(bytes[0], index);
            assert_eq!(
                postcard::from_bytes::<ClientMessage>(&bytes).unwrap(),
                message
            );
        }
    }

    #[test]
    fn tool_messages_round_trip() {
        let requests = vec![
            ClientMessage::ListTools { request_id: 4 },
            ClientMessage::CallTool {
                request_id: 5,
                device_id: "00000000-0000-0000-0000-00000000A001".into(),
                tool: "describe_ui".into(),
                arguments_json: r#"{"format":"json"}"#.into(),
            },
        ];
        for message in requests {
            let bytes = postcard::to_allocvec(&message).unwrap();
            assert_eq!(
                postcard::from_bytes::<ClientMessage>(&bytes).unwrap(),
                message
            );
        }
        let replies = vec![
            ReplyResult::Tools {
                tools: vec![RemoteTool {
                    name: "list_apps".into(),
                    title: "List apps".into(),
                }],
            },
            ReplyResult::Tool(ToolResult {
                text: "[]".into(),
                images: vec![ToolImage {
                    mime_type: "image/png".into(),
                    data: vec![0x89, b'P', b'N', b'G'],
                }],
                is_error: false,
                truncated: true,
            }),
        ];
        for result in replies {
            let message = HostMessage::Reply {
                request_id: 5,
                result,
            };
            let bytes = postcard::to_allocvec(&message).unwrap();
            assert_eq!(
                postcard::from_bytes::<HostMessage>(&bytes).unwrap(),
                message
            );
        }
    }

    /// Version 1 peers (the iOS app in the field) keep decoding what they always did: the
    /// variants they know keep their positions and their bytes.
    #[test]
    fn version_one_messages_keep_their_bytes() {
        let cases: Vec<(ClientMessage, Vec<u8>)> = vec![
            (ClientMessage::SubscribeDevices, vec![0]),
            (
                ClientMessage::Boot {
                    request_id: 1,
                    device_id: "A".into(),
                },
                vec![1, 1, 1, b'A'],
            ),
            (
                ClientMessage::Screenshot {
                    request_id: 2,
                    device_id: "A".into(),
                },
                vec![12, 2, 1, b'A'],
            ),
            (
                ClientMessage::Ping {
                    nonce: 3,
                    client_time_us: 4,
                },
                vec![13, 3, 4],
            ),
            (
                ClientMessage::Goodbye {
                    reason: GoodbyeReason::ClientLeaving,
                },
                vec![14, 2],
            ),
        ];
        for (message, bytes) in cases {
            assert_eq!(postcard::to_allocvec(&message).unwrap(), bytes);
            assert_eq!(
                postcard::from_bytes::<ClientMessage>(&bytes).unwrap(),
                message
            );
        }
        let host: Vec<(HostMessage, Vec<u8>)> = vec![
            (
                HostMessage::Reply {
                    request_id: 7,
                    result: ReplyResult::Done,
                },
                vec![1, 7, 0],
            ),
            (
                HostMessage::Reply {
                    request_id: 7,
                    result: ReplyResult::Screenshot {
                        png: vec![9],
                        orientation: Orientation::LandscapeLeft,
                    },
                },
                vec![1, 7, 2, 1, 9, 1],
            ),
            (
                HostMessage::Reply {
                    request_id: 7,
                    result: ReplyResult::Failed(RemoteError {
                        code: ErrorCode::Unsupported,
                        message: "no".into(),
                    }),
                },
                vec![1, 7, 3, 2, 2, b'n', b'o'],
            ),
            (
                HostMessage::Pong {
                    nonce: 1,
                    client_time_us: 2,
                    host_time_us: 3,
                },
                vec![6, 1, 2, 3],
            ),
            (
                HostMessage::Goodbye {
                    reason: GoodbyeReason::Revoked,
                },
                vec![7, 1],
            ),
        ];
        for (message, bytes) in host {
            assert_eq!(postcard::to_allocvec(&message).unwrap(), bytes);
            assert_eq!(
                postcard::from_bytes::<HostMessage>(&bytes).unwrap(),
                message
            );
        }
        // The new variants come after every version 1 variant.
        assert_eq!(
            postcard::to_allocvec(&ClientMessage::ListTools { request_id: 0 }).unwrap()[0],
            15
        );
        let tools = HostMessage::Reply {
            request_id: 0,
            result: ReplyResult::Tools { tools: vec![] },
        };
        assert_eq!(postcard::to_allocvec(&tools).unwrap(), vec![1, 0, 4, 0]);
    }

    #[test]
    fn agent_messages_round_trip_after_every_older_variant() {
        assert_eq!(ClientMessage::SubscribeAgents.min_version(), 6);
        assert_eq!(
            postcard::to_allocvec(&ClientMessage::SubscribeAgents).unwrap(),
            vec![22]
        );
        let message = HostMessage::Agents(RemoteAgents {
            server: RemoteAgentServer {
                status: RemoteAgentServerStatus::Failed("The socket is in use.".into()),
                address: None,
            },
            driving: vec![],
            replaces: false,
            activity: vec![RemoteActivity {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                tool: "network_requests".into(),
                summary: "List network requests".into(),
                device_id: None,
                started_at_ms: 1_765_000_000_000,
                finished_at_ms: Some(1_765_000_000_005),
                outcome: RemoteActivityOutcome::Failed("No capture is running.".into()),
                by_this_client: true,
            }],
            setup: vec![RemoteAgentSetup {
                client: "Claude Code".into(),
                snippet: "claude mcp add --scope user tether -- \"/Users/someone/tether-mcp\""
                    .into(),
                hint: "Run it in Terminal.".into(),
            }],
        });
        assert_eq!(message.min_version(), 6);
        let bytes = postcard::to_allocvec(&message).unwrap();
        assert_eq!(bytes[0], 11);
        assert_eq!(
            postcard::from_bytes::<HostMessage>(&bytes).unwrap(),
            message
        );
    }

    #[test]
    fn an_input_refusal_follows_every_older_variant() {
        let message = HostMessage::InputRefused {
            device_id: "00000000-0000-0000-0000-00000000A001".into(),
            message: "Touch input needs Tether's test runner on the device.".into(),
        };
        assert_eq!(message.min_version(), 8);
        let bytes = postcard::to_allocvec(&message).unwrap();
        assert_eq!(bytes[0], 12);
        assert_eq!(
            postcard::from_bytes::<HostMessage>(&bytes).unwrap(),
            message
        );
    }

    #[test]
    fn session_messages_follow_every_older_variant() {
        let client = [
            (
                ClientMessage::ShowDevices {
                    device_ids: vec!["A".into(), "B".into()],
                },
                25,
            ),
            (
                ClientMessage::EndSession {
                    request_id: 1,
                    device_id: "A".into(),
                },
                26,
            ),
            (
                ClientMessage::TakeOver {
                    request_id: 2,
                    device_id: "A".into(),
                },
                27,
            ),
        ];
        for (message, index) in client {
            assert_eq!(message.min_version(), 10);
            let bytes = postcard::to_allocvec(&message).unwrap();
            assert_eq!(bytes[0], index);
            assert_eq!(
                postcard::from_bytes::<ClientMessage>(&bytes).unwrap(),
                message
            );
        }
        let host = [
            (
                HostMessage::DeviceSessions {
                    sessions: vec![
                        RemoteDeviceSession {
                            device_id: "A".into(),
                            holder: RemoteSessionHolder::Person { name: "Ana".into() },
                            since_ms: 1_800_000_000_000,
                            waiting_ms_left: Some(240_000),
                        },
                        RemoteDeviceSession {
                            device_id: "B".into(),
                            holder: RemoteSessionHolder::Agent { name: None },
                            since_ms: 1_800_000_000_000,
                            waiting_ms_left: None,
                        },
                        RemoteDeviceSession {
                            device_id: "C".into(),
                            holder: RemoteSessionHolder::You,
                            since_ms: 1_800_000_000_000,
                            waiting_ms_left: None,
                        },
                    ],
                },
                13,
            ),
            (
                HostMessage::SessionEnded(RemoteSessionEnded {
                    device_id: "A".into(),
                    device_name: "Test iPhone".into(),
                    reason: RemoteSessionEndReason::TakenOver { by: "Ben".into() },
                    at_ms: 1_800_000_060_000,
                }),
                14,
            ),
        ];
        for (message, index) in host {
            assert_eq!(message.min_version(), 10);
            let bytes = postcard::to_allocvec(&message).unwrap();
            assert_eq!(bytes[0], index);
            assert_eq!(
                postcard::from_bytes::<HostMessage>(&bytes).unwrap(),
                message
            );
        }
    }

    #[test]
    fn a_touch_update_is_small() {
        let message = ClientMessage::Touches {
            device_id: "0F9C2C9E-6A43-4F0B-9E57-3E0A6D7F1B22".into(),
            touches: vec![TouchPoint {
                finger: 0,
                phase: TouchPhase::Moved,
                x: 0.5,
                y: 0.5,
            }],
        };
        assert!(postcard::to_allocvec(&message).unwrap().len() <= 56);
    }
}
