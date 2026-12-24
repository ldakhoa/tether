//! The screen of a held device for a program of its holder: live pictures out, touches, keys and
//! other input in, while they happen.
//!
//! The program opens a WebSocket at the hub (`GET /api/v1/bookings/{id}/screen`). The hub asks
//! the Mac to dial a circuit for it (`HubMessage::OpenLeaseScreen`) and passes whole messages
//! between the two ([`frames`]) without reading them. It is a circuit of its own, and not a
//! stream of the lease channel: a hold has one lease channel, which speaks yamux and belongs to
//! the `tether-fleet` client that moves the hold's files and ports, while this one ends at a
//! program that knows nothing but WebSocket messages. Pictures that wait for a slow reader also
//! never stand in front of a file.
//!
//! What a client could try, and what stops it here:
//!
//! * A flood of input: one message is worked on at a time, [`QUEUED_INPUT`] wait, and the rest
//!   stays in the sender's own connection. Moves that wait are joined.
//! * A huge message: [`MAX_INPUT`] is checked before anything is read.
//! * A reader that stops: pictures wait up to [`MAX_QUEUED`] bytes and are then dropped up to the
//!   next key picture; a write that takes longer than [`STALLED`] ends the socket.
//! * A second socket: a hold serves one ([`Screen`]); the next one waits until the fingers of the
//!   last are lifted.
//! * Input that runs into a tool call: whoever comes second is refused ([`super::turn`]).
//! * A finger left down: whatever ends the socket lifts every finger before the turn is given
//!   back, and the device's own sessions lift them once more before the next owner gets the
//!   device ([`ScreenDevice::lift`]).
//! * Watching to keep a device: only input that was accepted counts as activity of the hold.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::activity::Activity;
use super::scope::Io;
use super::turn::Turn;
use crate::agent::DeviceAgent;

pub mod frames;
mod input;
mod pictures;
mod serve;
#[cfg(test)]
mod tests;

pub use input::{Phase, Touch};
pub use pictures::Pictures;

/// The version of the messages, in the hello and in the header of every picture.
pub const VERSION: u8 = 1;
/// The largest message from the client.
pub const MAX_INPUT: usize = 16 * 1024;
/// The largest message with text for the client.
pub const MAX_TEXT: usize = 64 * 1024;
/// The largest picture, with its header.
pub const MAX_PICTURE: usize = 4 * 1024 * 1024;
/// The bytes in front of each picture.
pub const PICTURE_HEADER: usize = 16;
/// What pictures that wait for the reader take together.
pub const MAX_QUEUED: usize = 4 * 1024 * 1024;
/// The input messages that wait while one is worked on.
pub const QUEUED_INPUT: usize = 64;
/// The most fingers down at once.
pub const MAX_FINGERS: usize = 5;
/// The most characters one text message types.
pub const MAX_TYPED: usize = 4096;
/// The pictures a second of a JPEG stream: the bounds, and the rate without a choice.
pub const JPEG_FPS: std::ops::RangeInclusive<u8> = 1..=15;
pub const DEFAULT_JPEG_FPS: u8 = 5;
/// A reader that takes nothing for this long ends the socket, and so does a hub that is silent
/// for as long ([`ALIVE_INTERVAL`]).
pub const STALLED: Duration = Duration::from_secs(10);
/// How often the hub says that the client is still there.
pub const ALIVE_INTERVAL: Duration = Duration::from_secs(3);
/// How long the device may take to show its first format.
const OPEN_LIMIT: Duration = Duration::from_secs(10);

/// What a tool call hears while the screen socket has the turn.
pub const INPUT_GOES_ON: &str = "The screen socket of this hold has a finger down or is still sending input. Nothing was done. Lift the finger and try again.";
/// What a client hears when it may not use the screen.
pub const NO_SCREEN: &str = "This hold does not allow the screen socket. The Mac's owner can turn it on with --fleet-agent-screen, and the hub's operator can allow it for the pool.";

/// The limits of the client's socket at the hub.
pub fn socket_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    crate::protocol::socket_limits(MAX_INPUT, MAX_PICTURE + 2 * MAX_TEXT)
}

/// How the pictures of one socket are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// JPEG pictures at this rate. H.264 without one.
    pub jpeg_fps: Option<u8>,
}

/// A stable answer code. A client matches the code, never the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    InvalidRequest,
    /// The sequence number is not larger than the last one.
    OldSequence,
    /// A tool call or another operation has the device.
    Busy,
    /// Anything but a touch, while a finger is down.
    FingerDown,
    /// A finger that began twice, or moved or ended without beginning.
    WrongFinger,
    Unsupported,
    DeviceFailed,
    /// The step ran as one of the hold's tools and failed; the sentence is the tool's.
    ActionFailed,
    HoldEnded,
    WatchingOff,
    /// This device gives JPEG pictures only.
    H264NotOffered,
    NotBooted,
    /// The display is gone, as when the device restarts.
    ScreenLost,
    Stalled,
}

impl Code {
    /// Fixed, so that no path, name or provider output leaves the Mac in it.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::InvalidRequest => "Check the message and its fields.",
            Self::OldSequence => "Give each message a larger sequence number than the last one.",
            Self::Busy => {
                "Another step runs on the device. Nothing was done. Try again when it ends."
            }
            Self::FingerDown => "Lift every finger first. Nothing was done.",
            Self::WrongFinger => {
                "A finger begins once, and moves or ends only after it began. Nothing was done."
            }
            Self::Unsupported => "This device cannot do that.",
            Self::DeviceFailed => {
                "The device did not take this touch. Every finger was lifted; begin again."
            }
            Self::ActionFailed => "The device could not do this.",
            Self::HoldEnded => "The hold ended.",
            Self::WatchingOff => "The Mac's owner does not let anyone watch its devices.",
            Self::H264NotOffered => {
                "This device cannot encode H.264. Connect again with codec=jpeg."
            }
            Self::NotBooted => "The device is not running. Start it, then connect again.",
            Self::ScreenLost => {
                "The device's screen went away, as when it restarts. Connect again."
            }
            Self::Stalled => "The pictures were not read for 10 seconds. Connect again.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Jpeg,
}

/// What the pictures that follow look like. Coordinates of touches are parts of this picture.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Format {
    pub codec: Codec,
    /// The picture as sent, in pixels.
    pub width: u32,
    pub height: u32,
    /// The screen in points, the unit of the tools' coordinates in portrait.
    pub point_width: f64,
    pub point_height: f64,
    /// The screen's own pixels in one point.
    pub scale: f64,
    /// How the device is turned. The picture itself is never turned.
    pub orientation: String,
}

/// A screen that was opened. Dropping it stops the pictures.
pub trait Feed: Send + Sync + 'static {
    /// The next picture is to be a key picture.
    fn keyframe(&self);
}

/// How a touch message went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touched {
    pub result: Result<(), Code>,
    /// Whether a finger is down now.
    pub down: bool,
}

/// What a device takes as input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inputs {
    /// The messages it takes, by their `type`.
    pub features: Vec<&'static str>,
    /// How many fingers it takes at once.
    pub fingers: usize,
}

/// The screen of a held device, on the machine that has it.
#[async_trait::async_trait]
pub trait ScreenDevice: Send + Sync + 'static {
    async fn inputs(&self) -> Inputs;

    /// Start sending pictures to `pictures`, a format first.
    async fn open(&self, options: Options, pictures: Arc<Pictures>) -> Result<Box<dyn Feed>, Code>;

    /// Send one change of the fingers, under the hold's admission. A message that does not fit
    /// the fingers that are down changes nothing. After [`Code::DeviceFailed`] every finger was
    /// lifted, or `down` says that this is still to be done.
    async fn touch(&self, touches: &[Touch]) -> Touched;

    /// Lift every finger, whoever holds the device now, and say whether none is down.
    async fn lift(&self) -> bool;
}

/// The screen of one hold: one socket at a time, in the hold's order of actions.
pub struct Screen {
    pub(super) device: Arc<dyn ScreenDevice>,
    /// Runs keys, text, buttons, scrolls and turns as the hold's tools.
    pub(super) agent: Arc<dyn DeviceAgent>,
    pub(super) turn: Turn,
    pub(super) activity: Activity,
    /// The hold ended.
    pub(super) cancel: CancellationToken,
    /// The hold waits for these before the device is released.
    pub(super) tasks: TaskTracker,
    pub(super) one: Arc<Semaphore>,
}

impl Screen {
    /// The hold's one place for a socket, once the last socket lifted its fingers. None when the
    /// hold ends first.
    pub(crate) async fn place(&self) -> Option<OwnedSemaphorePermit> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => None,
            place = self.one.clone().acquire_owned() => place.ok(),
        }
    }

    pub(crate) fn activity(&self) -> Activity {
        self.activity.clone()
    }

    /// Serve `socket` on the hold's own tasks. `kept` is dropped when it is over, fingers lifted.
    pub(super) fn spawn(
        self: &Arc<Self>,
        socket: Box<dyn Io>,
        options: Options,
        kept: impl Send + 'static,
    ) {
        let screen = self.clone();
        self.tasks.spawn(async move {
            serve::serve(&screen, socket, options).await;
            drop(kept);
        });
    }
}
