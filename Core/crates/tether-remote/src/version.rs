//! Protocol versions and their negotiation.
//!
//! The first bytes of each hello are fixed forever: the magic `TTHR`, then the lowest and highest
//! version the sender speaks (big-endian `u16`s). A peer reads only those to choose the highest
//! common version or reject with [`crate::Rejection::VersionMismatch`], so any future version can
//! still tell an old peer why they cannot talk.

use serde::{Deserialize, Serialize};

/// The version this build speaks best.
///
/// - 1: devices, streams, input, screenshots.
/// - 2: adds tool calls (`ListTools`, `CallTool` and their replies), which a client sends only
///   on a session that settled on 2 or later.
/// - 3: adds foldable stream state, fold requests and touches tied to the displayed screen.
///   Only used on a session that settled on 3 or later.
/// - 4: adds host-rendered 3D foldable model frames (`ConfigureFoldableModel`, `FoldableModelAck`,
///   `FoldableModelFrame`, `FoldableModelUnavailable`) for clients that warp live video onto the
///   3D shell.
/// - 5: adds `VideoCodec::Mjpeg` for clients without H.264 decoding or hosts without hardware video encoding. Adds browser media upload chunks.
/// - 6: adds what agents do through the host's MCP server (`SubscribeAgents`, `Agents`), for a
///   browser's Agent tab and MCP pill.
/// - 7: adds a presentation time to `FoldableModelFrame`, so a client plays the 3D shell's motion
///   by the host's animation clock instead of by arrival. Appended as the frame's last field,
///   which older peers ignore.
/// - 8: adds `InputRefused`, why a device did not take input, which has no reply of its own.
/// - 9: adds installing an app a browser uploads (`AppUploadChunk`, `CancelAppUpload`), which the
///   host installs only once its person approves. Only used on a session that settled on 9 or
///   later.
/// - 10: adds device sessions on a host that keeps one person per device: what a client shows
///   (`ShowDevices`), ending and taking over a session (`EndSession`, `TakeOver`), who holds each
///   device (`DeviceSessions`) and why a session ended without its person (`SessionEnded`). An
///   older client is refused someone else's device through the replies and `InputRefused`.
/// - 11: adds a device's sound: a client names the one device it wants to hear (`Listen`), the
///   host says what it may hear of each device (`DeviceSound`) and sends Opus packets
///   (`SoundPacket`). A host sends neither to a client that has not listened, so older clients
///   and ones that never ask get no sound.
/// - 12: adds optional browser microphone input.
/// - 13: adds session links for the holder and exact resume requests.
/// - 14: binds takeover confirmation to one specific hold. Older peers can still display
///   sessions, but a device ID alone cannot identify the confirmed hold.
/// - 15: a page can declare and stream passive previews without taking a free device.
/// - 16: sends the browser each device and its opaque registration together, so a
///   replacement with the same device ID cannot inherit a review in progress.
/// - 17: adds what a device looks like (`DeviceAppearances`): its exact model and the finish of its
///   housing, so a page draws the frame around the picture as the Mac app does.
/// - 18: a client acknowledges video frames as they come (`VideoAck`), so the host knows what is
///   still on its way and what the link carries. An older client's link is judged by its
///   reports alone.
pub const PROTOCOL_VERSION: u16 = 18;
/// The oldest version this build still speaks.
pub const MIN_PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRange {
    pub min: u16,
    pub max: u16,
}

impl VersionRange {
    pub const CURRENT: VersionRange = VersionRange {
        min: MIN_PROTOCOL_VERSION,
        max: PROTOCOL_VERSION,
    };

    /// The highest version both ranges contain.
    pub fn negotiate(self, other: VersionRange) -> Option<u16> {
        let high = self.max.min(other.max);
        let low = self.min.max(other.min);
        (low <= high && self.min <= self.max && other.min <= other.max).then_some(high)
    }
}

impl Default for VersionRange {
    fn default() -> Self {
        Self::CURRENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_highest_common_version() {
        let ours = VersionRange { min: 1, max: 3 };
        assert_eq!(ours.negotiate(VersionRange { min: 2, max: 5 }), Some(3));
        assert_eq!(ours.negotiate(VersionRange { min: 1, max: 1 }), Some(1));
    }

    #[test]
    fn refuses_disjoint_or_inverted_ranges() {
        let ours = VersionRange { min: 1, max: 1 };
        assert_eq!(ours.negotiate(VersionRange { min: 2, max: 2 }), None);
        assert_eq!(ours.negotiate(VersionRange { min: 1, max: 0 }), None);
    }
}
