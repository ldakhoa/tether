//! The shapes messages and events take in JavaScript.
//!
//! The protocol's own types are serialised with `postcard` for the wire; these mirror them for
//! the page, as plain objects: a `type` field names the variant, field names are camelCase and
//! enum values are camelCase strings (`"landscapeLeft"`). Byte fields (`data`, `png`, keys)
//! become `Uint8Array`s. 64-bit counters and timestamps become numbers: microsecond clocks stay
//! below 2^53 for a few hundred years, so nothing is lost.
//!
//! Every conversion matches on every variant, so adding one to the protocol fails to compile
//! here until the page's shape for it is decided.

use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;
use tether_remote as remote;
use tether_remote::connection::PairedHost;

/// Declares a field-less enum that mirrors a protocol enum, with conversions both ways.
macro_rules! mirror_enum {
    ($(#[$meta:meta])* $name:ident => $remote:path { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name {
            $($variant),+
        }

        impl From<$remote> for $name {
            fn from(value: $remote) -> Self {
                use $remote as R;
                match value {
                    $(R::$variant => $name::$variant),+
                }
            }
        }

        impl From<$name> for $remote {
            fn from(value: $name) -> Self {
                use $remote as R;
                match value {
                    $($name::$variant => R::$variant),+
                }
            }
        }
    };
}

mirror_enum!(DeviceKind => remote::DeviceKind { Simulator, Emulator, Physical });
mirror_enum!(DevicePlatform => remote::DevicePlatform { Ios, IpadOs, WatchOs, TvOs, VisionOs, Android });
mirror_enum!(DeviceState => remote::DeviceState { Shutdown, Booting, Booted, ShuttingDown, Unavailable });
mirror_enum!(
    /// How the device is held: `"portrait"`, `"landscapeLeft"` (top edge to the left),
    /// `"portraitUpsideDown"` or `"landscapeRight"` (top edge to the right).
    Orientation => remote::Orientation { Portrait, LandscapeLeft, PortraitUpsideDown, LandscapeRight }
);
mirror_enum!(HardwareButton => remote::HardwareButton { Home, Lock, VolumeUp, VolumeDown, Siri, AppSwitcher });
mirror_enum!(TouchPhase => remote::TouchPhase { Began, Moved, Ended, Cancelled });
mirror_enum!(VideoCodec => remote::VideoCodec { H264, Hevc, Mjpeg });
mirror_enum!(ErrorCode => remote::ErrorCode { DeviceNotFound, NotBooted, Unsupported, Failed, Busy });
mirror_enum!(Posture => remote::Posture { Closed, HalfOpen, Open, Unknown });
mirror_enum!(Appearance => remote::Appearance { Dark, Light });
mirror_enum!(FoldableDisplayKind => remote::FoldableDisplayKind { Cover, Inner });
mirror_enum!(GoodbyeReason => remote::GoodbyeReason { ServerStopping, Revoked, ClientLeaving });

impl Orientation {
    /// Reads `"portrait"`, `"landscapeLeft"` and so on.
    pub fn parse(name: &str) -> Option<Orientation> {
        match name {
            "portrait" => Some(Orientation::Portrait),
            "landscapeLeft" => Some(Orientation::LandscapeLeft),
            "portraitUpsideDown" => Some(Orientation::PortraitUpsideDown),
            "landscapeRight" => Some(Orientation::LandscapeRight),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Orientation::Portrait => "portrait",
            Orientation::LandscapeLeft => "landscapeLeft",
            Orientation::PortraitUpsideDown => "portraitUpsideDown",
            Orientation::LandscapeRight => "landscapeRight",
        }
    }
}

/// One finger, in normalised native coordinates (0…1 across the portrait screen).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TouchPoint {
    pub finger: u8,
    pub phase: TouchPhase,
    pub x: f32,
    pub y: f32,
}

impl From<TouchPoint> for remote::TouchPoint {
    fn from(touch: TouchPoint) -> Self {
        remote::TouchPoint {
            finger: touch.finger,
            phase: touch.phase.into(),
            x: touch.x,
            y: touch.y,
        }
    }
}

impl From<remote::TouchPoint> for TouchPoint {
    fn from(touch: remote::TouchPoint) -> Self {
        TouchPoint {
            finger: touch.finger,
            phase: touch.phase.into(),
            x: touch.x,
            y: touch.y,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCapabilities {
    pub touch: bool,
    pub multi_touch: bool,
    pub keyboard: bool,
    pub buttons: bool,
    pub rotation: bool,
}

impl From<remote::DeviceCapabilities> for DeviceCapabilities {
    fn from(value: remote::DeviceCapabilities) -> Self {
        let remote::DeviceCapabilities {
            touch,
            multi_touch,
            keyboard,
            buttons,
            rotation,
        } = value;
        DeviceCapabilities {
            touch,
            multi_touch,
            keyboard,
            buttons,
            rotation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevice {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub registration_id: Option<String>,
    pub name: String,
    pub kind: DeviceKind,
    pub platform: DevicePlatform,
    pub os_version: String,
    pub model_name: String,
    pub state: DeviceState,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub unavailability_reason: Option<String>,
    pub can_boot: bool,
}

/// What a device looks like, for the frame the page draws around its picture (version 17).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAppearance {
    pub device_id: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub model_identifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub enclosure_color: Option<String>,
}

impl From<remote::RemoteDeviceAppearance> for DeviceAppearance {
    fn from(value: remote::RemoteDeviceAppearance) -> Self {
        let remote::RemoteDeviceAppearance {
            device_id,
            model_identifier,
            enclosure_color,
        } = value;
        DeviceAppearance {
            device_id,
            model_identifier,
            enclosure_color,
        }
    }
}

impl From<remote::RemoteDevice> for RemoteDevice {
    fn from(value: remote::RemoteDevice) -> Self {
        let remote::RemoteDevice {
            id,
            name,
            kind,
            platform,
            os_version,
            model_name,
            state,
            unavailability_reason,
            can_boot,
        } = value;
        RemoteDevice {
            id,
            registration_id: None,
            name,
            kind: kind.into(),
            platform: platform.into(),
            os_version,
            model_name,
            state: state.into(),
            unavailability_reason,
            can_boot,
        }
    }
}

/// A stream's format: picture size in pixels and display size in points, both in the native
/// (portrait) orientation, and how the device is held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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

impl From<remote::StreamInfo> for StreamInfo {
    fn from(value: remote::StreamInfo) -> Self {
        let remote::StreamInfo {
            stream_id,
            device_id,
            codec,
            width,
            height,
            point_width,
            point_height,
            orientation,
            capabilities,
        } = value;
        StreamInfo {
            stream_id,
            device_id,
            codec: codec.into(),
            width,
            height,
            point_width,
            point_height,
            orientation: orientation.into(),
            capabilities: capabilities.into(),
        }
    }
}

/// What the page asks of the host. Request ids are the page's own; the host echoes them in
/// `reply` events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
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
        device_id: String,
        /// 1…60.
        max_fps: u8,
        /// Long side of the picture in pixels; 0 is the native resolution.
        #[serde(default)]
        max_long_side: u32,
        #[serde(default = "default_codecs")]
        codecs: Vec<VideoCodec>,
        #[serde(default)]
        preview_only: bool,
    },
    StopStream {
        stream_id: u32,
    },
    RequestKeyframe {
        stream_id: u32,
    },
    Feedback {
        stream_id: u32,
        frames_received: u32,
        frames_dropped: u32,
        latency_ms: f32,
        backlog_bytes: u32,
    },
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
    /// A key by its USB HID usage (keyboard page 7) and modifier bits: 1 shift, 2 control,
    /// 4 option, 8 command.
    Key {
        device_id: String,
        usage: u16,
        #[serde(default)]
        modifiers: u8,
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
        nonce: f64,
        client_time_us: f64,
    },
    Goodbye {
        reason: GoodbyeReason,
    },
    /// Asks which tools the host offers; needs a session on protocol version 2 or later.
    ListTools {
        request_id: u32,
    },
    /// Calls a tool with its arguments as a JSON object in a string (`JSON.stringify(args)`).
    CallTool {
        request_id: u32,
        device_id: String,
        tool: String,
        arguments_json: String,
    },
    MediaUploadChunk {
        request_id: u32,
        device_id: String,
        file_extension: String,
        offset: u32,
        total_bytes: u32,
        data: ByteBuf,
    },
    SetPosture {
        request_id: u32,
        device_id: String,
        target: FoldTarget,
    },
    FoldableTouches {
        stream_id: u32,
        display_revision: u32,
        touches: Vec<TouchPoint>,
    },
    ConfigureFoldableModel {
        stream_id: u32,
        enabled: bool,
        view_width: f32,
        view_height: f32,
        pixels_per_point: f32,
        appearance: Appearance,
    },
    FoldableModelAck {
        stream_id: u32,
        sequence: f64,
    },
    /// The page has this video frame and all before it; needs version 18. The client sends it by
    /// itself.
    VideoAck {
        stream_id: u32,
        sequence: f64,
    },
    /// Asks for `agents` events now and after every change; needs version 6.
    SubscribeAgents,
    /// Part of an app file for the host to install, after asking its person; needs version 9.
    AppUploadChunk {
        request_id: u32,
        device_id: String,
        file_name: String,
        offset: u32,
        total_bytes: u32,
        data: ByteBuf,
    },
    /// Gives up the app upload to a device; needs version 9.
    CancelAppUpload {
        device_id: String,
    },
    /// The devices the page shows now; needs version 10.
    ShowDevices {
        device_ids: Vec<String>,
        #[serde(default)]
        preview_ids: Vec<String>,
    },
    /// Ends this person's session on a device; needs version 10.
    EndSession {
        request_id: u32,
        device_id: String,
    },
    /// Legacy device-only request. Never use as a fallback for TakeOverExact.
    TakeOver {
        request_id: u32,
        device_id: String,
    },
    /// The one device whose sound the page wants, or none; needs version 11.
    Listen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_id: Option<String>,
    },
    Microphone {
        stream_id: u32,
        microphone_id: u32,
        active: bool,
    },
    MicrophonePacket {
        microphone_id: u32,
        data: ByteBuf,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FoldTarget {
    Posture { posture: Posture },
    HingeAngle { degrees: f64 },
}

impl From<FoldTarget> for remote::FoldTarget {
    fn from(target: FoldTarget) -> Self {
        match target {
            FoldTarget::Posture { posture } => Self::Posture(posture.into()),
            FoldTarget::HingeAngle { degrees } => Self::HingeAngle(degrees),
        }
    }
}

impl From<remote::FoldTarget> for FoldTarget {
    fn from(target: remote::FoldTarget) -> Self {
        match target {
            remote::FoldTarget::Posture(posture) => Self::Posture {
                posture: posture.into(),
            },
            remote::FoldTarget::HingeAngle(degrees) => Self::HingeAngle { degrees },
        }
    }
}

fn default_codecs() -> Vec<VideoCodec> {
    vec![VideoCodec::H264]
}

impl From<ClientMessage> for remote::ClientMessage {
    fn from(message: ClientMessage) -> Self {
        use remote::ClientMessage as R;
        match message {
            ClientMessage::SubscribeDevices => R::SubscribeDevices,
            ClientMessage::Boot {
                request_id,
                device_id,
            } => R::Boot {
                request_id,
                device_id,
            },
            ClientMessage::Shutdown {
                request_id,
                device_id,
            } => R::Shutdown {
                request_id,
                device_id,
            },
            ClientMessage::StartStream {
                request_id,
                device_id,
                max_fps,
                max_long_side,
                codecs,
                preview_only,
            } => {
                let request = remote::StreamRequest {
                    device_id,
                    max_fps: max_fps.clamp(1, 120),
                    max_long_side,
                    codecs: codecs.into_iter().map(Into::into).collect(),
                };
                if preview_only {
                    R::PreviewStream {
                        request_id,
                        request,
                    }
                } else {
                    R::StartStream {
                        request_id,
                        request,
                    }
                }
            }
            ClientMessage::StopStream { stream_id } => R::StopStream { stream_id },
            ClientMessage::RequestKeyframe { stream_id } => R::RequestKeyframe { stream_id },
            ClientMessage::Feedback {
                stream_id,
                frames_received,
                frames_dropped,
                latency_ms,
                backlog_bytes,
            } => R::Feedback(remote::StreamFeedback {
                stream_id,
                frames_received,
                frames_dropped,
                latency_ms,
                backlog_bytes,
            }),
            ClientMessage::Touches { device_id, touches } => R::Touches {
                device_id,
                touches: touches.into_iter().map(Into::into).collect(),
            },
            ClientMessage::Button { device_id, button } => R::Button {
                device_id,
                button: button.into(),
            },
            ClientMessage::Text { device_id, text } => R::Text { device_id, text },
            ClientMessage::Key {
                device_id,
                usage,
                modifiers,
            } => R::Key {
                device_id,
                key: remote::KeyPress { usage, modifiers },
            },
            ClientMessage::SetOrientation {
                request_id,
                device_id,
                orientation,
            } => R::SetOrientation {
                request_id,
                device_id,
                orientation: orientation.into(),
            },
            ClientMessage::Screenshot {
                request_id,
                device_id,
            } => R::Screenshot {
                request_id,
                device_id,
            },
            ClientMessage::Ping {
                nonce,
                client_time_us,
            } => R::Ping {
                nonce: micros(nonce),
                client_time_us: micros(client_time_us),
            },
            ClientMessage::Goodbye { reason } => R::Goodbye {
                reason: reason.into(),
            },
            ClientMessage::ListTools { request_id } => R::ListTools { request_id },
            ClientMessage::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            } => R::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            },
            ClientMessage::SubscribeAgents => R::SubscribeAgents,
            ClientMessage::AppUploadChunk {
                request_id,
                device_id,
                file_name,
                offset,
                total_bytes,
                data,
            } => R::AppUploadChunk {
                request_id,
                device_id,
                file_name,
                offset,
                total_bytes,
                data: data.into_vec(),
            },
            ClientMessage::CancelAppUpload { device_id } => R::CancelAppUpload { device_id },
            ClientMessage::ShowDevices {
                device_ids,
                preview_ids,
            } => {
                if preview_ids.is_empty() {
                    R::ShowDevices { device_ids }
                } else {
                    R::ShowDeviceViews {
                        device_ids,
                        preview_ids,
                    }
                }
            }
            ClientMessage::ResumeSession {
                request_id,
                device_id,
                session_id,
            } => R::ResumeSession {
                request_id,
                device_id,
                session_id,
            },
            ClientMessage::EndSession {
                request_id,
                device_id,
            } => R::EndSession {
                request_id,
                device_id,
            },
            ClientMessage::TakeOver {
                request_id,
                device_id,
            } => R::TakeOver {
                request_id,
                device_id,
            },
            ClientMessage::TakeOverExact {
                request_id,
                device_id,
                takeover_id,
            } => R::TakeOverExact {
                request_id,
                device_id,
                takeover_id,
            },
            ClientMessage::Listen { device_id } => R::Listen { device_id },
            ClientMessage::Microphone {
                stream_id,
                microphone_id,
                active,
            } => R::Microphone {
                stream_id,
                microphone_id,
                active,
            },
            ClientMessage::MicrophonePacket {
                microphone_id,
                data,
            } => R::MicrophonePacket {
                microphone_id,
                data: data.into_vec(),
            },
            ClientMessage::MediaUploadChunk {
                request_id,
                device_id,
                file_extension,
                offset,
                total_bytes,
                data,
            } => R::MediaUploadChunk {
                request_id,
                device_id,
                file_extension,
                offset,
                total_bytes,
                data: data.into_vec(),
            },
            ClientMessage::SetPosture {
                request_id,
                device_id,
                target,
            } => R::SetPosture {
                request_id,
                device_id,
                target: target.into(),
            },
            ClientMessage::FoldableTouches {
                stream_id,
                display_revision,
                touches,
            } => R::FoldableTouches {
                stream_id,
                display_revision,
                touches: touches.into_iter().map(Into::into).collect(),
            },
            ClientMessage::ConfigureFoldableModel {
                stream_id,
                enabled,
                view_width,
                view_height,
                pixels_per_point,
                appearance,
            } => R::ConfigureFoldableModel {
                stream_id,
                enabled,
                view_width,
                view_height,
                pixels_per_point,
                appearance: appearance.into(),
            },
            ClientMessage::FoldableModelAck {
                stream_id,
                sequence,
            } => R::FoldableModelAck {
                stream_id,
                sequence: micros(sequence),
            },
            ClientMessage::VideoAck {
                stream_id,
                sequence,
            } => R::VideoAck {
                stream_id,
                sequence: micros(sequence),
            },
        }
    }
}

impl From<remote::ClientMessage> for ClientMessage {
    fn from(message: remote::ClientMessage) -> Self {
        use remote::ClientMessage as R;
        match message {
            R::SubscribeDevices => ClientMessage::SubscribeDevices,
            R::Boot {
                request_id,
                device_id,
            } => ClientMessage::Boot {
                request_id,
                device_id,
            },
            R::Shutdown {
                request_id,
                device_id,
            } => ClientMessage::Shutdown {
                request_id,
                device_id,
            },
            R::StartStream {
                request_id,
                request,
            } => ClientMessage::StartStream {
                request_id,
                preview_only: false,
                device_id: request.device_id,
                max_fps: request.max_fps,
                max_long_side: request.max_long_side,
                codecs: request.codecs.into_iter().map(Into::into).collect(),
            },
            R::PreviewStream {
                request_id,
                request,
            } => ClientMessage::StartStream {
                request_id,
                preview_only: true,
                device_id: request.device_id,
                max_fps: request.max_fps,
                max_long_side: request.max_long_side,
                codecs: request.codecs.into_iter().map(Into::into).collect(),
            },
            R::StopStream { stream_id } => ClientMessage::StopStream { stream_id },
            R::RequestKeyframe { stream_id } => ClientMessage::RequestKeyframe { stream_id },
            R::Feedback(feedback) => ClientMessage::Feedback {
                stream_id: feedback.stream_id,
                frames_received: feedback.frames_received,
                frames_dropped: feedback.frames_dropped,
                latency_ms: feedback.latency_ms,
                backlog_bytes: feedback.backlog_bytes,
            },
            R::Touches { device_id, touches } => ClientMessage::Touches {
                device_id,
                touches: touches.into_iter().map(Into::into).collect(),
            },
            R::Button { device_id, button } => ClientMessage::Button {
                device_id,
                button: button.into(),
            },
            R::Text { device_id, text } => ClientMessage::Text { device_id, text },
            R::Key { device_id, key } => ClientMessage::Key {
                device_id,
                usage: key.usage,
                modifiers: key.modifiers,
            },
            R::SetOrientation {
                request_id,
                device_id,
                orientation,
            } => ClientMessage::SetOrientation {
                request_id,
                device_id,
                orientation: orientation.into(),
            },
            R::Screenshot {
                request_id,
                device_id,
            } => ClientMessage::Screenshot {
                request_id,
                device_id,
            },
            R::Ping {
                nonce,
                client_time_us,
            } => ClientMessage::Ping {
                nonce: nonce as f64,
                client_time_us: client_time_us as f64,
            },
            R::Goodbye { reason } => ClientMessage::Goodbye {
                reason: reason.into(),
            },
            R::ListTools { request_id } => ClientMessage::ListTools { request_id },
            R::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            } => ClientMessage::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            },
            R::SubscribeAgents => ClientMessage::SubscribeAgents,
            R::AppUploadChunk {
                request_id,
                device_id,
                file_name,
                offset,
                total_bytes,
                data,
            } => ClientMessage::AppUploadChunk {
                request_id,
                device_id,
                file_name,
                offset,
                total_bytes,
                data: ByteBuf::from(data),
            },
            R::CancelAppUpload { device_id } => ClientMessage::CancelAppUpload { device_id },
            R::ShowDevices { device_ids } => ClientMessage::ShowDevices {
                device_ids,
                preview_ids: vec![],
            },
            R::ShowDeviceViews {
                device_ids,
                preview_ids,
            } => ClientMessage::ShowDevices {
                device_ids,
                preview_ids,
            },
            R::ResumeSession {
                request_id,
                device_id,
                session_id,
            } => ClientMessage::ResumeSession {
                request_id,
                device_id,
                session_id,
            },
            R::EndSession {
                request_id,
                device_id,
            } => ClientMessage::EndSession {
                request_id,
                device_id,
            },
            R::TakeOver {
                request_id,
                device_id,
            } => ClientMessage::TakeOver {
                request_id,
                device_id,
            },
            R::TakeOverExact {
                request_id,
                device_id,
                takeover_id,
            } => ClientMessage::TakeOverExact {
                request_id,
                device_id,
                takeover_id,
            },
            R::Listen { device_id } => ClientMessage::Listen { device_id },
            R::Microphone {
                stream_id,
                microphone_id,
                active,
            } => ClientMessage::Microphone {
                stream_id,
                microphone_id,
                active,
            },
            R::MicrophonePacket {
                microphone_id,
                data,
            } => ClientMessage::MicrophonePacket {
                microphone_id,
                data: data.into(),
            },
            R::MediaUploadChunk {
                request_id,
                device_id,
                file_extension,
                offset,
                total_bytes,
                data,
            } => ClientMessage::MediaUploadChunk {
                request_id,
                device_id,
                file_extension,
                offset,
                total_bytes,
                data: ByteBuf::from(data),
            },
            R::SetPosture {
                request_id,
                device_id,
                target,
            } => ClientMessage::SetPosture {
                request_id,
                device_id,
                target: target.into(),
            },
            R::FoldableTouches {
                stream_id,
                display_revision,
                touches,
            } => ClientMessage::FoldableTouches {
                stream_id,
                display_revision,
                touches: touches.into_iter().map(Into::into).collect(),
            },
            R::ConfigureFoldableModel {
                stream_id,
                enabled,
                view_width,
                view_height,
                pixels_per_point,
                appearance,
            } => ClientMessage::ConfigureFoldableModel {
                stream_id,
                enabled,
                view_width,
                view_height,
                pixels_per_point,
                appearance: appearance.into(),
            },
            R::FoldableModelAck {
                stream_id,
                sequence,
            } => ClientMessage::FoldableModelAck {
                stream_id,
                sequence: sequence as f64,
            },
            R::VideoAck {
                stream_id,
                sequence,
            } => ClientMessage::VideoAck {
                stream_id,
                sequence: sequence as f64,
            },
        }
    }
}

/// A JavaScript number of microseconds (or a counter) as the protocol's `u64`. Negative and
/// non-finite numbers become 0; fractions are dropped.
pub fn micros(value: f64) -> u64 {
    if value.is_finite() && value > 0.0 {
        value as u64
    } else {
        0
    }
}

/// The answer to a request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReplyResult {
    Done,
    StreamStarted {
        info: StreamInfo,
    },
    /// The PNG is already turned upright.
    Screenshot {
        png: ByteBuf,
        orientation: Orientation,
    },
    Failed {
        code: ErrorCode,
        message: String,
    },
    /// The tools the host lets this page call.
    Tools {
        tools: Vec<RemoteTool>,
    },
    /// A tool's output: `text` is JSON for tools asked for JSON.
    Tool {
        text: String,
        images: Vec<ToolImage>,
        is_error: bool,
        truncated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTool {
    pub name: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolImage {
    pub mime_type: String,
    pub data: ByteBuf,
}

impl From<remote::ReplyResult> for ReplyResult {
    fn from(result: remote::ReplyResult) -> Self {
        use remote::ReplyResult as R;
        match result {
            R::Done => ReplyResult::Done,
            R::StreamStarted(info) => ReplyResult::StreamStarted { info: info.into() },
            R::Screenshot { png, orientation } => ReplyResult::Screenshot {
                png: ByteBuf::from(png),
                orientation: orientation.into(),
            },
            R::Failed(error) => ReplyResult::Failed {
                code: error.code.into(),
                message: error.message,
            },
            R::Tools { tools } => ReplyResult::Tools {
                tools: tools
                    .into_iter()
                    .map(|tool| RemoteTool {
                        name: tool.name,
                        title: tool.title,
                    })
                    .collect(),
            },
            R::Tool(result) => ReplyResult::Tool {
                text: result.text,
                images: result
                    .images
                    .into_iter()
                    .map(|image| ToolImage {
                        mime_type: image.mime_type,
                        data: ByteBuf::from(image.data),
                    })
                    .collect(),
                is_error: result.is_error,
                truncated: result.truncated,
            },
        }
    }
}

/// Why the host refused, before a session was established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RejectionReason {
    VersionMismatch,
    WrongCode,
    PairingNotOpen,
    PairingBusy,
    RateLimited,
    NotPaired,
    AuthenticationFailed,
    HostMismatch,
    ProtocolViolation,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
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

impl From<remote::FoldableScreenMesh> for FoldableScreenMesh {
    fn from(mesh: remote::FoldableScreenMesh) -> Self {
        Self {
            xs: mesh.xs,
            ys: mesh.ys,
            screen_col_start: mesh.screen_col_start,
            screen_col_end: mesh.screen_col_end,
            screen_row_start: mesh.screen_row_start,
            screen_row_end: mesh.screen_row_end,
            screen_x: mesh.screen_x,
            screen_y: mesh.screen_y,
            screen_width: mesh.screen_width,
            screen_height: mesh.screen_height,
            points: mesh.points,
            depths: mesh.depths,
            outline: mesh.outline,
            display_width: mesh.display_width,
            display_height: mesh.display_height,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoldableButtonRegion {
    pub button: HardwareButton,
    pub outline: Vec<f32>,
    pub centre_x: f32,
    pub centre_y: f32,
    pub depth: f32,
}

impl From<remote::FoldableButtonRegion> for FoldableButtonRegion {
    fn from(region: remote::FoldableButtonRegion) -> Self {
        Self {
            button: region.button.into(),
            outline: region.outline,
            centre_x: region.centre_x,
            centre_y: region.centre_y,
            depth: region.depth,
        }
    }
}

/// Whether the host's MCP server is on, in an `agents` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentServerStatus {
    Stopped,
    Running,
    Failed,
}

/// The host's MCP server: `{ status, agents, message?, address? }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentServer {
    pub status: AgentServerStatus,
    /// Agents connected now; 0 unless running.
    pub agents: u32,
    /// Why it failed, for `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

impl From<remote::RemoteAgentServer> for AgentServer {
    fn from(server: remote::RemoteAgentServer) -> Self {
        let (status, agents, message) = match server.status {
            remote::RemoteAgentServerStatus::Stopped => (AgentServerStatus::Stopped, 0, None),
            remote::RemoteAgentServerStatus::Running { agents } => {
                (AgentServerStatus::Running, agents, None)
            }
            remote::RemoteAgentServerStatus::Failed(message) => {
                (AgentServerStatus::Failed, 0, Some(message))
            }
        };
        Self {
            status,
            agents,
            message,
            address: server.address,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityOutcome {
    Running,
    Succeeded,
    Failed,
    Denied,
}

/// One tool call: `{ id, tool, summary, deviceId?, startedAtMs, finishedAtMs?, outcome, message?,
/// byThisClient }`, times in milliseconds since the Unix epoch on the host's clock.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub id: String,
    pub tool: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub started_at_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<f64>,
    pub outcome: ActivityOutcome,
    /// Why it failed, for `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub by_this_client: bool,
}

impl From<remote::RemoteActivity> for Activity {
    fn from(activity: remote::RemoteActivity) -> Self {
        let (outcome, message) = match activity.outcome {
            remote::RemoteActivityOutcome::Running => (ActivityOutcome::Running, None),
            remote::RemoteActivityOutcome::Succeeded => (ActivityOutcome::Succeeded, None),
            remote::RemoteActivityOutcome::Failed(message) => {
                (ActivityOutcome::Failed, Some(message))
            }
            remote::RemoteActivityOutcome::Denied => (ActivityOutcome::Denied, None),
        };
        Self {
            id: activity.id,
            tool: activity.tool,
            summary: activity.summary,
            device_id: activity.device_id,
            started_at_ms: activity.started_at_ms as f64,
            finished_at_ms: activity.finished_at_ms.map(|ms| ms as f64),
            outcome,
            message,
            by_this_client: activity.by_this_client,
        }
    }
}

/// Who holds a device: `{ kind: "you" }`, `{ kind: "person", name }` or `{ kind: "agent" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionHolder {
    You,
    Person {
        name: String,
    },
    Agent {
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

impl From<remote::RemoteSessionHolder> for SessionHolder {
    fn from(holder: remote::RemoteSessionHolder) -> Self {
        match holder {
            remote::RemoteSessionHolder::You => Self::You,
            remote::RemoteSessionHolder::Person { name } => Self::Person { name },
            remote::RemoteSessionHolder::Agent { name } => Self::Agent { name },
        }
    }
}

/// One device's session: `{ deviceId, holder, sinceMs, waitingMsLeft?, takeoverId? }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSession {
    pub device_id: String,
    pub holder: SessionHolder,
    /// When it started, in milliseconds since 1970 on the host's clock.
    pub since_ms: f64,
    /// While it waits for its person: milliseconds left when the host sent it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_ms_left: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub takeover_id: Option<String>,
}

impl From<remote::RemoteDeviceSession> for DeviceSession {
    fn from(session: remote::RemoteDeviceSession) -> Self {
        Self {
            device_id: session.device_id,
            holder: session.holder.into(),
            since_ms: session.since_ms as f64,
            waiting_ms_left: session.waiting_ms_left.map(|ms| ms as f64),
            takeover_id: None,
        }
    }
}

/// What the page may hear of one device: `{ deviceId, status }`, the status being
/// `{ kind: "available" }`, `{ kind: "playing", codec: "opus", sampleRate, channels }`,
/// `{ kind: "unavailable", reason }`, `{ kind: "heldByOther" }` or
/// `{ kind: "permissionMissing", reason }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSound {
    pub device_id: String,
    pub status: SoundStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SoundStatus {
    Available,
    #[serde(rename_all = "camelCase")]
    Playing {
        codec: &'static str,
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

impl From<remote::RemoteDeviceSound> for DeviceSound {
    fn from(sound: remote::RemoteDeviceSound) -> Self {
        use remote::SoundStatus as R;
        Self {
            device_id: sound.device_id,
            status: match sound.status {
                R::Available => SoundStatus::Available,
                R::Playing {
                    codec,
                    sample_rate,
                    channels,
                } => SoundStatus::Playing {
                    codec: match codec {
                        remote::AudioCodec::Opus => "opus",
                    },
                    sample_rate,
                    channels,
                },
                R::Unavailable { reason } => SoundStatus::Unavailable { reason },
                R::HeldByOther => SoundStatus::HeldByOther,
                R::PermissionMissing { reason } => SoundStatus::PermissionMissing { reason },
            },
        }
    }
}

/// Why a session ended: `{ kind: "takenOver", by }`, `{ kind: "expired" }`, `{ kind: "revoked" }`
/// or `{ kind: "stopped" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionEndReason {
    TakenOver { by: String },
    Expired,
    Revoked,
    Stopped,
}

impl From<remote::RemoteSessionEndReason> for SessionEndReason {
    fn from(reason: remote::RemoteSessionEndReason) -> Self {
        match reason {
            remote::RemoteSessionEndReason::TakenOver { by } => Self::TakenOver { by },
            remote::RemoteSessionEndReason::Expired => Self::Expired,
            remote::RemoteSessionEndReason::Revoked => Self::Revoked,
            remote::RemoteSessionEndReason::Stopped => Self::Stopped,
        }
    }
}

/// How to connect one kind of agent: `{ client, snippet, hint }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentSetup {
    pub client: String,
    pub snippet: String,
    pub hint: String,
}

impl From<remote::RemoteAgentSetup> for AgentSetup {
    fn from(setup: remote::RemoteAgentSetup) -> Self {
        Self {
            client: setup.client,
            snippet: setup.snippet,
            hint: setup.hint,
        }
    }
}

/// What the connection reports: its own progress (`paired`, `established`, `rejected`) and
/// every message from the host, one object each.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    /// Pairing finished: store the host's key before anything else.
    Paired {
        host_id: String,
        host_name: String,
        host_public_key: ByteBuf,
    },
    /// The session is up; messages may be sent.
    Established {
        host_id: String,
        host_name: String,
        version: u16,
    },
    /// The host refused. The connection is over.
    Rejected {
        reason: RejectionReason,
        /// For `rateLimited`: when the next attempt is accepted.
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_ms: Option<f64>,
        /// For `versionMismatch`: the versions the host speaks.
        #[serde(skip_serializing_if = "Option::is_none")]
        min_version: Option<u16>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_version: Option<u16>,
        /// A sentence for people.
        message: String,
    },
    Devices {
        devices: Vec<RemoteDevice>,
    },
    /// What the devices of the next list look like (version 17).
    DeviceAppearances {
        devices: Vec<DeviceAppearance>,
    },
    Reply {
        request_id: u32,
        result: ReplyResult,
    },
    /// The stream's format changed; later frames use it.
    StreamFormat {
        info: StreamInfo,
    },
    VideoFrame {
        stream_id: u32,
        sequence: f64,
        /// Host clock, microseconds.
        capture_time_us: f64,
        keyframe: bool,
        /// SPS and PPS on keyframes, each a NAL unit without a length or start code.
        parameter_sets: Vec<ByteBuf>,
        /// NAL units, each after a 4-byte big-endian length (AVCC).
        data: ByteBuf,
    },
    OrientationChanged {
        stream_id: u32,
        orientation: Orientation,
    },
    /// Advertises a foldable stream, then reports changes to its state.
    PostureChanged {
        stream_id: u32,
        posture: Posture,
        #[serde(skip_serializing_if = "Option::is_none")]
        hinge_angle: Option<f64>,
        settable: Vec<Posture>,
        angle_settable: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        unsupported_reason: Option<String>,
        display_revision: u32,
    },
    FoldableModelFrame {
        stream_id: u32,
        sequence: f64,
        active_display: FoldableDisplayKind,
        previewing_opening: bool,
        hinge_angle: f32,
        settled: bool,
        view_width: f32,
        view_height: f32,
        shell_png: ByteBuf,
        shell_x: f32,
        shell_y: f32,
        shell_width: f32,
        shell_height: f32,
        #[serde(skip_serializing_if = "Option::is_none")]
        screen: Option<Box<FoldableScreenMesh>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        outgoing: Option<Box<FoldableScreenMesh>>,
        buttons: Vec<FoldableButtonRegion>,
        /// When to show the frame, in microseconds on the host's animation clock (version 7).
        #[serde(skip_serializing_if = "Option::is_none")]
        presentation_us: Option<f64>,
    },
    FoldableModelUnavailable {
        stream_id: u32,
    },
    /// The host's MCP server and what agents do through it (version 6).
    Agents {
        server: AgentServer,
        driving: Vec<String>,
        replaces: bool,
        activity: Vec<Activity>,
        setup: Vec<AgentSetup>,
    },
    /// A device refused input the page sent (version 8): shown once, since input has no reply.
    InputRefused {
        device_id: String,
        message: String,
    },
    /// Who holds each device, on a host that keeps one person per device (version 10). A device
    /// missing from `sessions` is free.
    DeviceSessions {
        sessions: Vec<DeviceSession>,
    },
    SessionLinks {
        links: Vec<(String, String)>,
    },
    /// A session of this person's ended without them (version 10): shown once.
    SessionEnded {
        device_id: String,
        device_name: String,
        reason: SessionEndReason,
        at_ms: f64,
    },
    /// What the page may hear of each device (version 11); `enabled` is false while the host's
    /// sound switch is off.
    DeviceSound {
        enabled: bool,
        devices: Vec<DeviceSound>,
    },
    /// A piece of the sound of the device the page listens to (version 11): one Opus packet.
    SoundPacket {
        device_id: String,
        sequence: f64,
        /// Host clock, microseconds, as a video frame's.
        capture_time_us: f64,
        frames: u32,
        data: ByteBuf,
    },
    MicrophoneAvailable {
        stream_id: u32,
        available: bool,
    },
    MicrophoneState {
        microphone_id: u32,
        active: bool,
        reason: String,
    },
    StreamEnded {
        stream_id: u32,
        reason: String,
    },
    Pong {
        nonce: f64,
        client_time_us: f64,
        host_time_us: f64,
    },
    Goodbye {
        reason: GoodbyeReason,
    },
}

impl From<remote::Rejection> for Event {
    fn from(rejection: remote::Rejection) -> Self {
        use remote::Rejection as R;
        let message = rejection.to_string();
        let (reason, retry_after_ms, versions) = match rejection {
            R::VersionMismatch { min, max } => {
                (RejectionReason::VersionMismatch, None, Some((min, max)))
            }
            R::WrongCode => (RejectionReason::WrongCode, None, None),
            R::PairingNotOpen => (RejectionReason::PairingNotOpen, None, None),
            R::PairingBusy => (RejectionReason::PairingBusy, None, None),
            R::RateLimited { retry_after_ms } => (
                RejectionReason::RateLimited,
                Some(retry_after_ms as f64),
                None,
            ),
            R::NotPaired => (RejectionReason::NotPaired, None, None),
            R::AuthenticationFailed => (RejectionReason::AuthenticationFailed, None, None),
            R::HostMismatch => (RejectionReason::HostMismatch, None, None),
            R::ProtocolViolation => (RejectionReason::ProtocolViolation, None, None),
            R::Unavailable => (RejectionReason::Unavailable, None, None),
        };
        Event::Rejected {
            reason,
            retry_after_ms,
            min_version: versions.map(|(min, _)| min),
            max_version: versions.map(|(_, max)| max),
            message,
        }
    }
}

impl From<PairedHost> for Event {
    fn from(host: PairedHost) -> Self {
        Event::Paired {
            host_id: host.host_id,
            host_name: host.host_name,
            host_public_key: ByteBuf::from(host.host_public_key),
        }
    }
}

impl From<remote::HostMessage> for Event {
    fn from(message: remote::HostMessage) -> Self {
        use remote::HostMessage as R;
        match message {
            R::RegisteredDevices { devices } => Event::Devices {
                devices: devices
                    .into_iter()
                    .map(|entry| RemoteDevice {
                        registration_id: Some(entry.registration_id),
                        ..entry.device.into()
                    })
                    .collect(),
            },
            R::Devices { devices } => Event::Devices {
                devices: devices.into_iter().map(Into::into).collect(),
            },
            R::DeviceAppearances { devices } => Event::DeviceAppearances {
                devices: devices.into_iter().map(Into::into).collect(),
            },
            R::Reply { request_id, result } => Event::Reply {
                request_id,
                result: result.into(),
            },
            R::StreamFormat(info) => Event::StreamFormat { info: info.into() },
            R::VideoFrame(frame) => Event::VideoFrame {
                stream_id: frame.stream_id,
                sequence: frame.sequence as f64,
                capture_time_us: frame.capture_time_us as f64,
                keyframe: frame.keyframe,
                parameter_sets: frame
                    .parameter_sets
                    .into_iter()
                    .map(ByteBuf::from)
                    .collect(),
                data: ByteBuf::from(frame.data),
            },
            R::OrientationChanged {
                stream_id,
                orientation,
            } => Event::OrientationChanged {
                stream_id,
                orientation: orientation.into(),
            },
            R::PostureChanged { stream_id, state } => Event::PostureChanged {
                stream_id,
                posture: state.posture.into(),
                hinge_angle: state.hinge_angle,
                settable: state.settable.into_iter().map(Into::into).collect(),
                angle_settable: state.angle_settable,
                unsupported_reason: state.unsupported_reason,
                display_revision: state.display_revision,
            },
            R::FoldableModelFrame(frame) => {
                let mut meshes = frame.meshes.into_iter().map(FoldableScreenMesh::from);
                let screen = meshes.next().map(Box::new);
                let outgoing = meshes.next().map(Box::new);
                Event::FoldableModelFrame {
                    stream_id: frame.stream_id,
                    sequence: frame.sequence as f64,
                    active_display: frame.active_display.into(),
                    previewing_opening: frame.previewing_opening,
                    hinge_angle: frame.hinge_angle,
                    settled: frame.settled,
                    view_width: frame.view_width,
                    view_height: frame.view_height,
                    shell_png: ByteBuf::from(frame.shell_png),
                    shell_x: frame.shell_x,
                    shell_y: frame.shell_y,
                    shell_width: frame.shell_width,
                    shell_height: frame.shell_height,
                    screen,
                    outgoing,
                    buttons: frame.buttons.into_iter().map(Into::into).collect(),
                    presentation_us: frame.presentation_micros.map(|us| us as f64),
                }
            }
            R::FoldableModelUnavailable { stream_id } => {
                Event::FoldableModelUnavailable { stream_id }
            }
            R::Agents(agents) => Event::Agents {
                server: agents.server.into(),
                driving: agents.driving,
                replaces: agents.replaces,
                activity: agents.activity.into_iter().map(Into::into).collect(),
                setup: agents.setup.into_iter().map(Into::into).collect(),
            },
            R::InputRefused { device_id, message } => Event::InputRefused { device_id, message },
            R::SessionLinks { links } => Event::SessionLinks {
                links: links.into_iter().collect(),
            },
            R::DeviceSessions { sessions } => Event::DeviceSessions {
                sessions: sessions.into_iter().map(Into::into).collect(),
            },
            R::DeviceSessionsExact {
                sessions,
                mut takeover_ids,
            } => Event::DeviceSessions {
                sessions: sessions
                    .into_iter()
                    .map(|session| {
                        let mut row = DeviceSession::from(session);
                        row.takeover_id = takeover_ids
                            .remove(&row.device_id)
                            .filter(|id| !id.is_empty());
                        row
                    })
                    .collect(),
            },
            R::SessionEnded(ended) => Event::SessionEnded {
                device_id: ended.device_id,
                device_name: ended.device_name,
                reason: ended.reason.into(),
                at_ms: ended.at_ms as f64,
            },
            R::DeviceSound { enabled, devices } => Event::DeviceSound {
                enabled,
                devices: devices.into_iter().map(Into::into).collect(),
            },
            R::SoundPacket(packet) => Event::SoundPacket {
                device_id: packet.device_id,
                sequence: packet.sequence as f64,
                capture_time_us: packet.capture_time_us as f64,
                frames: packet.frames,
                data: ByteBuf::from(packet.data),
            },
            R::MicrophoneAvailable {
                stream_id,
                available,
            } => Event::MicrophoneAvailable {
                stream_id,
                available,
            },
            R::MicrophoneState {
                microphone_id,
                active,
                reason,
            } => Event::MicrophoneState {
                microphone_id,
                active,
                reason,
            },
            R::StreamEnded { stream_id, reason } => Event::StreamEnded { stream_id, reason },
            R::Pong {
                nonce,
                client_time_us,
                host_time_us,
            } => Event::Pong {
                nonce: nonce as f64,
                client_time_us: client_time_us as f64,
                host_time_us: host_time_us as f64,
            },
            R::Goodbye { reason } => Event::Goodbye {
                reason: reason.into(),
            },
        }
    }
}

impl From<remote::ClientEvent> for Event {
    fn from(event: remote::ClientEvent) -> Self {
        use remote::ClientEvent as R;
        match event {
            R::Paired(host) => host.into(),
            R::Established {
                host_id,
                host_name,
                version,
            } => Event::Established {
                host_id,
                host_name,
                version,
            },
            R::Message(message) => message.into(),
            R::Rejected(rejection) => rejection.into(),
        }
    }
}

/// Frames per second, capture-to-display latency and bitrate over the last second.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameStatistics {
    pub fps: f64,
    pub latency_median_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub bitrate_bps: f64,
}

impl From<remote::latency::FrameStatsSnapshot> for FrameStatistics {
    fn from(value: remote::latency::FrameStatsSnapshot) -> Self {
        FrameStatistics {
            fps: value.fps,
            latency_median_ms: value.latency_median_ms,
            latency_p95_ms: value.latency_p95_ms,
            bitrate_bps: value.bitrate_bps,
        }
    }
}

/// A point or a rectangle for the geometry helpers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a WebCodecs `VideoDecoder` is configured with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoderConfig {
    /// For example `"avc1.640020"`.
    pub codec: String,
    /// The `avcC` record (ISO/IEC 14496-15) built from the parameter sets.
    pub description: ByteBuf,
    /// The colour description the SPS carries, as a `VideoColorSpaceInit`; absent when it has
    /// none. A decoder reads the same from the stream; this is for a page that draws decoded
    /// pixels itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_space: Option<ColorSpace>,
}

/// A `VideoColorSpaceInit`: members WebCodecs has no name for are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorSpace {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primaries: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matrix: Option<String>,
    pub full_range: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mjpeg_codec_maps_both_ways() {
        let codec: VideoCodec = serde_json::from_value(json!("mjpeg")).unwrap();
        assert_eq!(remote::VideoCodec::from(codec), remote::VideoCodec::Mjpeg);
        assert_eq!(
            serde_json::to_value(VideoCodec::from(remote::VideoCodec::Mjpeg)).unwrap(),
            json!("mjpeg")
        );
    }

    #[test]
    fn client_messages_read_from_the_page_shape() {
        let message: ClientMessage = serde_json::from_value(json!({
            "type": "touches",
            "deviceId": "A",
            "touches": [{ "finger": 0, "phase": "began", "x": 0.25, "y": 0.5 }]
        }))
        .unwrap();
        assert_eq!(
            remote::ClientMessage::from(message),
            remote::ClientMessage::Touches {
                device_id: "A".into(),
                touches: vec![remote::TouchPoint {
                    finger: 0,
                    phase: remote::TouchPhase::Began,
                    x: 0.25,
                    y: 0.5
                }]
            }
        );

        let message: ClientMessage = serde_json::from_value(json!({
            "type": "startStream", "requestId": 3, "deviceId": "A", "maxFps": 200
        }))
        .unwrap();
        assert_eq!(
            remote::ClientMessage::from(message),
            remote::ClientMessage::StartStream {
                request_id: 3,
                request: remote::StreamRequest {
                    device_id: "A".into(),
                    max_fps: 120,
                    max_long_side: 0,
                    codecs: vec![remote::VideoCodec::H264],
                }
            }
        );

        let message: ClientMessage = serde_json::from_value(json!({
            "type": "key", "deviceId": "A", "usage": 0x28, "modifiers": 8
        }))
        .unwrap();
        assert_eq!(
            remote::ClientMessage::from(message),
            remote::ClientMessage::Key {
                device_id: "A".into(),
                key: remote::KeyPress {
                    usage: 0x28,
                    modifiers: 8
                }
            }
        );

        let message: ClientMessage = serde_json::from_value(json!({
            "type": "setOrientation", "requestId": 1, "deviceId": "A", "orientation": "landscapeLeft"
        }))
        .unwrap();
        assert!(matches!(
            remote::ClientMessage::from(message),
            remote::ClientMessage::SetOrientation {
                orientation: remote::Orientation::LandscapeLeft,
                ..
            }
        ));

        assert!(
            serde_json::from_value::<ClientMessage>(json!({ "type": "launchRockets" })).is_err()
        );
    }

    #[test]
    fn every_client_message_round_trips() {
        let messages = vec![
            remote::ClientMessage::SubscribeDevices,
            remote::ClientMessage::Boot {
                request_id: 1,
                device_id: "A".into(),
            },
            remote::ClientMessage::Shutdown {
                request_id: 2,
                device_id: "A".into(),
            },
            remote::ClientMessage::StopStream { stream_id: 4 },
            remote::ClientMessage::RequestKeyframe { stream_id: 4 },
            remote::ClientMessage::Feedback(remote::StreamFeedback {
                stream_id: 4,
                frames_received: 60,
                frames_dropped: 1,
                latency_ms: 31.5,
                backlog_bytes: 1000,
            }),
            remote::ClientMessage::Button {
                device_id: "A".into(),
                button: remote::HardwareButton::Lock,
            },
            remote::ClientMessage::Text {
                device_id: "A".into(),
                text: "héllo".into(),
            },
            remote::ClientMessage::Screenshot {
                request_id: 5,
                device_id: "A".into(),
            },
            remote::ClientMessage::Ping {
                nonce: 7,
                client_time_us: 1_765_000_000_000_000,
            },
            remote::ClientMessage::Goodbye {
                reason: remote::GoodbyeReason::ClientLeaving,
            },
            remote::ClientMessage::ListTools { request_id: 6 },
            remote::ClientMessage::CallTool {
                request_id: 7,
                device_id: "A".into(),
                tool: "read_logs".into(),
                arguments_json: r#"{"limit":50}"#.into(),
            },
            remote::ClientMessage::SubscribeAgents,
            remote::ClientMessage::AppUploadChunk {
                request_id: 8,
                device_id: "A".into(),
                file_name: "Sample.ipa".into(),
                offset: 0,
                total_bytes: 3,
                data: vec![1, 2, 3],
            },
            remote::ClientMessage::CancelAppUpload {
                device_id: "A".into(),
            },
            remote::ClientMessage::ShowDevices {
                device_ids: vec!["A".into(), "B".into()],
            },
            remote::ClientMessage::ShowDeviceViews {
                device_ids: vec!["A".into(), "B".into()],
                preview_ids: vec!["B".into()],
            },
            remote::ClientMessage::PreviewStream {
                request_id: 19,
                request: remote::StreamRequest {
                    device_id: "B".into(),
                    max_fps: 20,
                    max_long_side: 576,
                    codecs: vec![remote::VideoCodec::Mjpeg],
                },
            },
            remote::ClientMessage::ResumeSession {
                request_id: 17,
                device_id: "A".into(),
                session_id: "hold".into(),
            },
            remote::ClientMessage::EndSession {
                request_id: 9,
                device_id: "A".into(),
            },
            remote::ClientMessage::TakeOver {
                request_id: 10,
                device_id: "A".into(),
            },
            remote::ClientMessage::TakeOverExact {
                request_id: 18,
                device_id: "A".into(),
                takeover_id: "marker".into(),
            },
            remote::ClientMessage::Listen {
                device_id: Some("A".into()),
            },
            remote::ClientMessage::Listen { device_id: None },
            remote::ClientMessage::Microphone {
                stream_id: 5,
                microphone_id: 12,
                active: true,
            },
            remote::ClientMessage::MicrophonePacket {
                microphone_id: 12,
                data: vec![0, 128, 255, 127],
            },
        ];
        for message in messages {
            let page = serde_json::to_value(ClientMessage::from(message.clone())).unwrap();
            let back: ClientMessage = serde_json::from_value(page).unwrap();
            assert_eq!(remote::ClientMessage::from(back), message);
        }
    }

    #[test]
    fn events_take_the_page_shape() {
        let event = Event::from(remote::ClientEvent::Message(remote::HostMessage::Reply {
            request_id: 9,
            result: remote::ReplyResult::StreamStarted(remote::StreamInfo {
                stream_id: 2,
                device_id: "A".into(),
                codec: remote::VideoCodec::H264,
                width: 1206,
                height: 2622,
                point_width: 402.0,
                point_height: 874.0,
                orientation: remote::Orientation::LandscapeRight,
                capabilities: remote::DeviceCapabilities {
                    touch: true,
                    multi_touch: true,
                    keyboard: true,
                    buttons: true,
                    rotation: false,
                },
            }),
        }));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "type": "reply",
                "requestId": 9,
                "result": {
                    "type": "streamStarted",
                    "info": {
                        "streamId": 2, "deviceId": "A", "codec": "h264",
                        "width": 1206, "height": 2622, "pointWidth": 402.0, "pointHeight": 874.0,
                        "orientation": "landscapeRight",
                        "capabilities": {
                            "touch": true, "multiTouch": true, "keyboard": true,
                            "buttons": true, "rotation": false
                        }
                    }
                }
            })
        );

        let event = Event::from(remote::ClientEvent::Rejected(
            remote::Rejection::RateLimited {
                retry_after_ms: 4000,
            },
        ));
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["type"], "rejected");
        assert_eq!(value["reason"], "rateLimited");
        assert_eq!(value["retryAfterMs"], 4000.0);
        assert!(value.get("minVersion").is_none());
        assert!(value["message"].as_str().unwrap().contains("4000"));

        let event = Event::from(remote::ClientEvent::Message(remote::HostMessage::Devices {
            devices: vec![remote::RemoteDevice {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: "Test iPhone".into(),
                kind: remote::DeviceKind::Simulator,
                platform: remote::DevicePlatform::IpadOs,
                os_version: "26.0".into(),
                model_name: "iPad Pro".into(),
                state: remote::DeviceState::ShuttingDown,
                unavailability_reason: None,
                can_boot: true,
            }],
        }));
        assert_eq!(
            serde_json::to_value(event).unwrap()["devices"][0],
            json!({
                "id": "00000000-0000-0000-0000-00000000A001", "name": "Test iPhone",
                "kind": "simulator", "platform": "ipadOs", "osVersion": "26.0",
                "modelName": "iPad Pro", "state": "shuttingDown", "canBoot": true
            })
        );
    }

    #[test]
    fn device_registrations_follow_their_own_rows() {
        let row = |id: &str, registration: &str| remote::RegisteredRemoteDevice {
            device: remote::RemoteDevice {
                id: id.into(),
                name: "Test phone".into(),
                kind: remote::DeviceKind::Emulator,
                platform: remote::DevicePlatform::Android,
                os_version: "16".into(),
                model_name: "Phone".into(),
                state: remote::DeviceState::Booted,
                unavailability_reason: None,
                can_boot: true,
            },
            registration_id: registration.into(),
        };
        let event = Event::from(remote::HostMessage::RegisteredDevices {
            devices: vec![row("B", "second"), row("A", "first")],
        });
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["type"], "devices");
        assert_eq!(value["devices"][0]["id"], "B");
        assert_eq!(value["devices"][0]["registrationId"], "second");
        assert_eq!(value["devices"][1]["id"], "A");
        assert_eq!(value["devices"][1]["registrationId"], "first");
    }

    #[test]
    fn a_devices_looks_take_the_page_shape() {
        let event = Event::from(remote::HostMessage::DeviceAppearances {
            devices: vec![
                remote::RemoteDeviceAppearance {
                    device_id: "A".into(),
                    model_identifier: Some("iPhone18,1".into()),
                    enclosure_color: Some("8".into()),
                },
                remote::RemoteDeviceAppearance {
                    device_id: "B".into(),
                    model_identifier: Some("iPad15,7".into()),
                    enclosure_color: None,
                },
            ],
        });
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "type": "deviceAppearances",
                "devices": [
                    { "deviceId": "A", "modelIdentifier": "iPhone18,1", "enclosureColor": "8" },
                    { "deviceId": "B", "modelIdentifier": "iPad15,7" }
                ]
            })
        );
    }

    #[test]
    fn tool_messages_take_the_page_shape() {
        let message: ClientMessage = serde_json::from_value(json!({
            "type": "callTool", "requestId": 3, "deviceId": "A", "tool": "list_apps",
            "argumentsJson": "{\"format\":\"json\"}"
        }))
        .unwrap();
        assert_eq!(
            remote::ClientMessage::from(message),
            remote::ClientMessage::CallTool {
                request_id: 3,
                device_id: "A".into(),
                tool: "list_apps".into(),
                arguments_json: r#"{"format":"json"}"#.into(),
            }
        );

        let event = Event::from(remote::ClientEvent::Message(remote::HostMessage::Reply {
            request_id: 4,
            result: remote::ReplyResult::Tools {
                tools: vec![remote::RemoteTool {
                    name: "describe_ui".into(),
                    title: "Describe the screen".into(),
                }],
            },
        }));
        assert_eq!(
            serde_json::to_value(event).unwrap()["result"],
            json!({
                "type": "tools",
                "tools": [{ "name": "describe_ui", "title": "Describe the screen" }]
            })
        );

        let event = Event::from(remote::ClientEvent::Message(remote::HostMessage::Reply {
            request_id: 5,
            result: remote::ReplyResult::Tool(remote::ToolResult {
                text: "done".into(),
                images: vec![remote::ToolImage {
                    mime_type: "image/png".into(),
                    data: vec![1, 2],
                }],
                is_error: true,
                truncated: false,
            }),
        }));
        assert_eq!(
            serde_json::to_value(event).unwrap()["result"],
            json!({
                "type": "tool", "text": "done",
                "images": [{ "mimeType": "image/png", "data": [1, 2] }],
                "isError": true, "truncated": false
            })
        );
    }

    #[test]
    fn agent_messages_take_the_page_shape() {
        let message: ClientMessage =
            serde_json::from_value(json!({ "type": "subscribeAgents" })).unwrap();
        assert_eq!(
            remote::ClientMessage::from(message),
            remote::ClientMessage::SubscribeAgents
        );

        let event = Event::from(remote::ClientEvent::Message(remote::HostMessage::Agents(
            remote::RemoteAgents {
                server: remote::RemoteAgentServer {
                    status: remote::RemoteAgentServerStatus::Running { agents: 2 },
                    address: Some("~/Library/Application Support/Tether/mcp.sock".into()),
                },
                driving: vec!["A".into()],
                replaces: true,
                activity: vec![
                    remote::RemoteActivity {
                        id: "1".into(),
                        tool: "network_requests".into(),
                        summary: "List network requests".into(),
                        device_id: Some("A".into()),
                        started_at_ms: 1_765_000_000_000,
                        finished_at_ms: Some(1_765_000_000_005),
                        outcome: remote::RemoteActivityOutcome::Failed("No capture.".into()),
                        by_this_client: true,
                    },
                    remote::RemoteActivity {
                        id: "2".into(),
                        tool: "tap".into(),
                        summary: "Tap".into(),
                        device_id: None,
                        started_at_ms: 1_765_000_000_100,
                        finished_at_ms: None,
                        outcome: remote::RemoteActivityOutcome::Running,
                        by_this_client: false,
                    },
                ],
                setup: vec![remote::RemoteAgentSetup {
                    client: "Codex".into(),
                    snippet: "codex mcp add tether -- tether-mcp".into(),
                    hint: "Run it in Terminal.".into(),
                }],
            },
        )));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "type": "agents",
                "server": {
                    "status": "running", "agents": 2,
                    "address": "~/Library/Application Support/Tether/mcp.sock"
                },
                "driving": ["A"],
                "replaces": true,
                "activity": [
                    {
                        "id": "1", "tool": "network_requests", "summary": "List network requests",
                        "deviceId": "A", "startedAtMs": 1_765_000_000_000.0,
                        "finishedAtMs": 1_765_000_000_005.0, "outcome": "failed",
                        "message": "No capture.", "byThisClient": true
                    },
                    {
                        "id": "2", "tool": "tap", "summary": "Tap",
                        "startedAtMs": 1_765_000_000_100.0, "outcome": "running",
                        "byThisClient": false
                    }
                ],
                "setup": [{
                    "client": "Codex", "snippet": "codex mcp add tether -- tether-mcp",
                    "hint": "Run it in Terminal."
                }]
            })
        );

        let event = Event::from(remote::ClientEvent::Message(remote::HostMessage::Agents(
            remote::RemoteAgents {
                server: remote::RemoteAgentServer {
                    status: remote::RemoteAgentServerStatus::Failed("In use.".into()),
                    address: None,
                },
                driving: vec![],
                replaces: false,
                activity: vec![],
                setup: vec![],
            },
        )));
        assert_eq!(
            serde_json::to_value(event).unwrap()["server"],
            json!({ "status": "failed", "agents": 0, "message": "In use." })
        );
    }

    #[test]
    fn an_input_refusal_takes_the_page_shape() {
        let event = Event::from(remote::ClientEvent::Message(
            remote::HostMessage::InputRefused {
                device_id: "A".into(),
                message: "Touch input needs set-up.".into(),
            },
        ));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "type": "inputRefused", "deviceId": "A", "message": "Touch input needs set-up." })
        );
    }

    #[test]
    fn a_takeover_marker_stays_with_its_device_and_requires_an_exact_request() {
        let session = |id: &str| remote::RemoteDeviceSession {
            device_id: id.into(),
            holder: remote::RemoteSessionHolder::Agent { name: None },
            since_ms: 1,
            waiting_ms_left: None,
        };
        let event = Event::from(remote::ClientEvent::Message(
            remote::HostMessage::DeviceSessionsExact {
                sessions: vec![session("B"), session("A"), session("C")],
                takeover_ids: [
                    ("A".into(), "marker".into()),
                    ("B".into(), String::new()),
                    ("D".into(), "unrelated".into()),
                ]
                .into(),
            },
        ));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "type": "deviceSessions", "sessions": [
                { "deviceId": "B", "holder": { "kind": "agent" }, "sinceMs": 1.0 },
                { "deviceId": "A", "holder": { "kind": "agent" }, "sinceMs": 1.0, "takeoverId": "marker" },
                { "deviceId": "C", "holder": { "kind": "agent" }, "sinceMs": 1.0 },
            ] })
        );
        let mut page = json!({ "type": "takeOverExact", "requestId": 3, "deviceId": "A" });
        assert!(serde_json::from_value::<ClientMessage>(page.clone()).is_err());
        page["takeoverId"] = json!("marker");
        let request: ClientMessage = serde_json::from_value(page).unwrap();
        assert_eq!(
            remote::ClientMessage::from(request),
            remote::ClientMessage::TakeOverExact {
                request_id: 3,
                device_id: "A".into(),
                takeover_id: "marker".into(),
            }
        );
    }

    #[test]
    fn page_previews_are_never_sent_as_ordinary_opens() {
        let show: ClientMessage = serde_json::from_value(json!({
            "type": "showDevices", "deviceIds": ["A", "B"], "previewIds": ["B"]
        }))
        .unwrap();
        assert_eq!(
            remote::ClientMessage::from(show),
            remote::ClientMessage::ShowDeviceViews {
                device_ids: vec!["A".into(), "B".into()],
                preview_ids: vec!["B".into()],
            }
        );
        let start: ClientMessage = serde_json::from_value(json!({
            "type": "startStream", "requestId": 5, "deviceId": "B", "maxFps": 20, "previewOnly": true
        })).unwrap();
        assert!(matches!(remote::ClientMessage::from(start),
            remote::ClientMessage::PreviewStream { request_id: 5, request } if request.device_id == "B"));
    }

    #[test]
    fn session_messages_take_the_page_shape() {
        let page: ClientMessage =
            serde_json::from_value(json!({ "type": "showDevices", "deviceIds": ["A"] })).unwrap();
        assert_eq!(
            remote::ClientMessage::from(page),
            remote::ClientMessage::ShowDevices {
                device_ids: vec!["A".into()]
            }
        );
        let page: ClientMessage =
            serde_json::from_value(json!({ "type": "takeOver", "requestId": 3, "deviceId": "A" }))
                .unwrap();
        assert_eq!(
            remote::ClientMessage::from(page),
            remote::ClientMessage::TakeOver {
                request_id: 3,
                device_id: "A".into()
            }
        );
        let event = Event::from(remote::ClientEvent::Message(
            remote::HostMessage::DeviceSessions {
                sessions: vec![
                    remote::RemoteDeviceSession {
                        device_id: "A".into(),
                        holder: remote::RemoteSessionHolder::Person { name: "Ana".into() },
                        since_ms: 1_800_000_000_000,
                        waiting_ms_left: Some(240_000),
                    },
                    remote::RemoteDeviceSession {
                        device_id: "B".into(),
                        holder: remote::RemoteSessionHolder::Agent { name: None },
                        since_ms: 1_800_000_000_000,
                        waiting_ms_left: None,
                    },
                    remote::RemoteDeviceSession {
                        device_id: "C".into(),
                        holder: remote::RemoteSessionHolder::You,
                        since_ms: 1_800_000_000_000,
                        waiting_ms_left: None,
                    },
                ],
            },
        ));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "type": "deviceSessions", "sessions": [
                { "deviceId": "A", "holder": { "kind": "person", "name": "Ana" },
                  "sinceMs": 1_800_000_000_000.0, "waitingMsLeft": 240_000.0 },
                { "deviceId": "B", "holder": { "kind": "agent" }, "sinceMs": 1_800_000_000_000.0 },
                { "deviceId": "C", "holder": { "kind": "you" }, "sinceMs": 1_800_000_000_000.0 },
            ] })
        );
        let event = Event::from(remote::ClientEvent::Message(
            remote::HostMessage::SessionEnded(remote::RemoteSessionEnded {
                device_id: "A".into(),
                device_name: "Test iPhone".into(),
                reason: remote::RemoteSessionEndReason::TakenOver { by: "Ben".into() },
                at_ms: 1_800_000_060_000,
            }),
        ));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "type": "sessionEnded", "deviceId": "A", "deviceName": "Test iPhone",
                    "reason": { "kind": "takenOver", "by": "Ben" }, "atMs": 1_800_000_060_000.0 })
        );
    }

    #[test]
    fn sound_messages_take_the_page_shape() {
        let page: ClientMessage =
            serde_json::from_value(json!({ "type": "listen", "deviceId": "A" })).unwrap();
        assert_eq!(
            remote::ClientMessage::from(page),
            remote::ClientMessage::Listen {
                device_id: Some("A".into())
            }
        );
        let page: ClientMessage = serde_json::from_value(json!({ "type": "listen" })).unwrap();
        assert_eq!(
            remote::ClientMessage::from(page),
            remote::ClientMessage::Listen { device_id: None }
        );
        let event = Event::from(remote::ClientEvent::Message(
            remote::HostMessage::DeviceSound {
                enabled: true,
                devices: vec![
                    remote::RemoteDeviceSound {
                        device_id: "A".into(),
                        status: remote::SoundStatus::Playing {
                            codec: remote::AudioCodec::Opus,
                            sample_rate: 48_000,
                            channels: 2,
                        },
                    },
                    remote::RemoteDeviceSound {
                        device_id: "B".into(),
                        status: remote::SoundStatus::Unavailable {
                            reason: "No sound.".into(),
                        },
                    },
                    remote::RemoteDeviceSound {
                        device_id: "C".into(),
                        status: remote::SoundStatus::HeldByOther,
                    },
                    remote::RemoteDeviceSound {
                        device_id: "D".into(),
                        status: remote::SoundStatus::PermissionMissing {
                            reason: "Allow it.".into(),
                        },
                    },
                    remote::RemoteDeviceSound {
                        device_id: "E".into(),
                        status: remote::SoundStatus::Available,
                    },
                ],
            },
        ));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "type": "deviceSound", "enabled": true, "devices": [
                { "deviceId": "A", "status": { "kind": "playing", "codec": "opus", "sampleRate": 48_000, "channels": 2 } },
                { "deviceId": "B", "status": { "kind": "unavailable", "reason": "No sound." } },
                { "deviceId": "C", "status": { "kind": "heldByOther" } },
                { "deviceId": "D", "status": { "kind": "permissionMissing", "reason": "Allow it." } },
                { "deviceId": "E", "status": { "kind": "available" } },
            ] })
        );
        let event = Event::from(remote::ClientEvent::Message(
            remote::HostMessage::SoundPacket(remote::SoundPacket {
                device_id: "A".into(),
                sequence: 3,
                capture_time_us: 5_000_000,
                frames: 960,
                data: vec![0xFC, 0xFF],
            }),
        ));
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "type": "soundPacket", "deviceId": "A", "sequence": 3.0,
                    "captureTimeUs": 5_000_000.0, "frames": 960, "data": [0xFC, 0xFF] })
        );
    }

    #[test]
    fn orientation_names_match_serde() {
        for orientation in [
            Orientation::Portrait,
            Orientation::LandscapeLeft,
            Orientation::PortraitUpsideDown,
            Orientation::LandscapeRight,
        ] {
            assert_eq!(
                serde_json::to_value(orientation).unwrap(),
                json!(orientation.name())
            );
            assert_eq!(Orientation::parse(orientation.name()), Some(orientation));
        }
        assert_eq!(Orientation::parse("sideways"), None);
    }

    #[test]
    fn micros_saturate() {
        assert_eq!(micros(-1.0), 0);
        assert_eq!(micros(f64::NAN), 0);
        assert_eq!(micros(12.9), 12);
        assert_eq!(micros(1_765_000_000_000_000.0), 1_765_000_000_000_000);
    }
}
