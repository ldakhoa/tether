//! What client and host say to each other once a session is established (protocol version 1).
//!
//! Messages are encoded with `postcard`. Enum variants are identified by position, so within a
//! version variants and fields are only ever appended; anything else is a new protocol version.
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
    /// Parameter sets (SPS/PPS, plus VPS for HEVC) on every keyframe; empty otherwise.
    pub parameter_sets: Vec<Vec<u8>>,
    /// NAL units, each with a 4-byte big-endian length.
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
