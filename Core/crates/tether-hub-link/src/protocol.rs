//! The messages a Mac and a hub exchange, and the fixed parts of the link: paths, headers, limits
//! and close codes.
//!
//! The link is two kinds of WebSocket, both opened by the Mac and both authenticated with the
//! Mac's host token in `Authorization: Bearer <token>`:
//!
//! - The **control channel** at [`CONTROL_PATH`] carries JSON text messages: [`HostMessage`] from
//!   the Mac and [`HubMessage`] from the hub. The Mac says [`HostMessage::Hello`] first; the hub
//!   answers [`HubMessage::Welcome`] or closes with one of the `CLOSE_*` codes. Both sides send a
//!   WebSocket ping every [`HEARTBEAT_INTERVAL`] and treat the link as dead after
//!   [`HEARTBEAT_TIMEOUT`] without hearing anything.
//! - A **circuit** at [`CIRCUIT_PATH_PREFIX`]`<id>` carries the bytes of one proxied HTTP
//!   connection to the Mac's own page server, after the hub asked for it with
//!   [`HubMessage::OpenCircuit`]. Binary messages carry the bytes in order; an empty binary
//!   message ends that direction (as a TCP FIN does), and a close frame ends both. Text messages
//!   are not used on a circuit.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The version of this protocol. A hub states the one it speaks in [`HubMessage::Welcome`] and
/// closes with [`CLOSE_UNSUPPORTED_PROTOCOL`] when the Mac's is one it does not speak.
pub const PROTOCOL_VERSION: u32 = 1;

/// The control channel's path on the hub.
pub const CONTROL_PATH: &str = "/hub/v1/control";

/// The path of a circuit on the hub, followed by the circuit's id.
pub const CIRCUIT_PATH_PREFIX: &str = "/hub/v1/circuits/";

/// How often each side pings the other on the control channel.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);

/// How long either side waits without hearing anything before it gives the link up.
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(45);

/// How long a circuit the hub asked for stays claimable. The Mac dials it at once.
pub const CIRCUIT_CLAIM_TIMEOUT: Duration = Duration::from_secs(10);

/// The most bytes one binary message on a circuit carries. Writers split larger writes.
pub const MAX_CIRCUIT_CHUNK: usize = 64 * 1024;

/// The largest message either side accepts, on either kind of WebSocket.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// The most devices one [`HostMessage::Devices`] may list; a hub keeps no more than this.
pub const MAX_DEVICES: usize = 500;

/// The longest text a hub keeps for any one field the Mac reports (names, versions, reasons).
pub const MAX_FIELD_CHARS: usize = 200;

/// Close code: the hub does not know the token (any more). The close reason says so in a
/// sentence; the Mac stops retrying quickly.
pub const CLOSE_TOKEN_REVOKED: u16 = 4001;

/// Close code: the hub does not speak the protocol version the Mac said hello with.
pub const CLOSE_UNSUPPORTED_PROTOCOL: u16 = 4002;

/// Close code: another connection with the same token took this Mac's place. Two Macs given one
/// token would otherwise push each other out in turn.
pub const CLOSE_REPLACED: u16 = 4003;

/// Close code: the Mac broke the protocol (a malformed or unexpected message).
pub const CLOSE_PROTOCOL_ERROR: u16 = 4004;

/// A message from the Mac to the hub on the control channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    /// The first message: the protocol version the Mac speaks and the Tether version it runs.
    Hello {
        protocol: u32,
        tether_version: String,
    },
    /// The Mac's devices, all of them, sent after the welcome and whenever they change.
    Devices { devices: Vec<DeviceSummary> },
    /// The pairing code for the browser of [`HubMessage::StartPairing`] number `request`.
    PairingCode { request: u64, code: String },
    /// Why the Mac did not open a pairing for request `request`, in a sentence for the person.
    PairingFailed { request: u64, reason: String },
}

/// A message from the hub to the Mac on the control channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubMessage {
    /// The answer to hello: the protocol the hub speaks and the name it knows this Mac by.
    Welcome {
        protocol: u32,
        host_id: String,
        host_name: String,
    },
    /// Dial a circuit with this id and connect it to the page server.
    OpenCircuit { circuit: String },
    /// A member's browser asks to pair: open a pairing and answer with its code.
    /// `requester` names the member and their browser, for the Mac to show or log.
    StartPairing { request: u64, requester: String },
}

/// One device of a Mac, as the hub lists it. The values follow `tether_core::model`: `kind` is
/// `simulator`, `emulator` or `physical`; `platform` is `iOS`, `iPadOS`, `watchOS`, `tvOS`,
/// `visionOS` or `android`; `state` is `booted`, `booting`, `shutdown`, `shuttingDown` or
/// `unavailable`. They are strings so that a hub shows values it does not know yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSummary {
    /// The id the Mac's own page uses for the device, so `?device=<id>` selects it there.
    pub id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    pub state: String,
}

impl DeviceSummary {
    /// The summary with every field cut to [`MAX_FIELD_CHARS`] characters.
    pub fn truncated(mut self) -> Self {
        for field in [
            &mut self.id,
            &mut self.name,
            &mut self.kind,
            &mut self.platform,
            &mut self.state,
        ] {
            truncate(field);
        }
        if let Some(version) = self.os_version.as_mut() {
            truncate(version);
        }
        self
    }
}

/// Cuts `text` to [`MAX_FIELD_CHARS`] characters.
pub fn truncate(text: &mut String) {
    if let Some((index, _)) = text.char_indices().nth(MAX_FIELD_CHARS) {
        text.truncate(index);
    }
}

/// The WebSocket settings both sides use on both kinds of WebSocket: messages of at most
/// [`MAX_MESSAGE_BYTES`], and a write buffer that stays small, so that a slow reader holds back
/// the writer instead of growing memory, and frames leave at once.
pub fn websocket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(64 * 1024)
        .write_buffer_size(0)
        .max_write_buffer_size(4 * MAX_CIRCUIT_CHUNK)
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_have_a_stable_json_shape() {
        let hello = HostMessage::Hello {
            protocol: 1,
            tether_version: "0.3.1".into(),
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"type":"hello","protocol":1,"tether_version":"0.3.1"}"#
        );
        let open: HubMessage =
            serde_json::from_str(r#"{"type":"open_circuit","circuit":"abc"}"#).unwrap();
        assert_eq!(
            open,
            HubMessage::OpenCircuit {
                circuit: "abc".into()
            }
        );
        let device: DeviceSummary = serde_json::from_str(
            r#"{"id":"A","name":"Test iPhone","kind":"simulator","platform":"iOS","state":"booted"}"#,
        )
        .unwrap();
        assert_eq!(device.os_version, None);
    }

    #[test]
    fn truncation_keeps_whole_characters() {
        let mut text = "é".repeat(MAX_FIELD_CHARS + 5);
        truncate(&mut text);
        assert_eq!(text.chars().count(), MAX_FIELD_CHARS);
    }
}
