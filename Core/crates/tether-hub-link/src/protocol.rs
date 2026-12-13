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
//!
//!   The welcome lists the optional messages the hub accepts in `features`. A Mac sends one only
//!   when the hub listed it: a hub from before that message would close the link on it, and a
//!   hub that lists nothing is such a hub. A hub reads every message kind it does not know as
//!   nothing ([`HostMessage::Unknown`]), so the Macs of later versions do not break it either.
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

/// The feature a hub lists in [`HubMessage::Welcome`] when it takes [`HostMessage::Load`].
pub const FEATURE_LOAD: &str = "load";

/// The feature that says a side keeps one person per device. A Mac lists it in
/// [`HostMessage::Hello`] when it keeps device sessions; a hub lists it in [`HubMessage::Welcome`]
/// when it shows them. A Mac sends [`DeviceSummary::session`] only to a hub that lists it, and a
/// hub sends [`HubMessage::Members`] only to a Mac that lists it. A Mac whose hub does not list it
/// keeps its sessions to itself; a hub whose Mac does not list it shows no session states for
/// that Mac.
pub const FEATURE_SESSIONS: &str = "sessions";

/// How often a Mac reports its load to a hub that takes it.
pub const LOAD_INTERVAL: Duration = Duration::from_secs(5);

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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    /// The first message: the protocol version the Mac speaks and the Tether version it runs.
    Hello {
        protocol: u32,
        tether_version: String,
        /// What this Mac does beyond the base protocol, such as [`FEATURE_SESSIONS`]. A Mac from
        /// before features sends none, and a hub from before them ignores the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
    },
    /// The Mac's devices, all of them, sent after the welcome and whenever they change.
    Devices { devices: Vec<DeviceSummary> },
    /// The pairing code for the browser of [`HubMessage::StartPairing`] number `request`.
    PairingCode { request: u64, code: String },
    /// Why the Mac did not open a pairing for request `request`, in a sentence for the person.
    PairingFailed { request: u64, reason: String },
    /// How busy the Mac is, every [`LOAD_INTERVAL`], sent only to a hub whose welcome lists
    /// [`FEATURE_LOAD`].
    Load(LoadReport),
    /// A message of a later version: a hub reads it as nothing. Never sent.
    #[serde(other)]
    Unknown,
}

/// How busy a Mac is, as it reports it to a hub.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LoadReport {
    /// Processor use of the whole machine over the last interval, all cores together being 100.
    pub cpu_percent: f64,
    /// Memory in use, out of `memory_total_bytes`, as a percentage. In use is what apps hold,
    /// what the system has wired down and what the compressor holds; file cache that could be
    /// dropped at once is not (see `tether_hub_link::load`).
    pub memory_percent: f64,
    /// The memory the Mac has.
    pub memory_total_bytes: u64,
    /// Whether the Mac is starting a device right now.
    pub starting_device: bool,
}

impl LoadReport {
    /// The report with its percentages made finite and kept between 0 and 100, as a hub keeps it.
    pub fn sanitized(self) -> Self {
        let percent = |value: f64| {
            if value.is_finite() {
                value.clamp(0.0, 100.0)
            } else {
                0.0
            }
        };
        Self {
            cpu_percent: percent(self.cpu_percent),
            memory_percent: percent(self.memory_percent),
            ..self
        }
    }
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
        /// The optional messages this hub takes, such as [`FEATURE_LOAD`]. A hub from before
        /// features sends none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
        /// How long a device session waits for its holder to come back, for every Mac of the
        /// fleet, in seconds. Sent by a hub that lists [`FEATURE_SESSIONS`]; a Mac without it
        /// keeps its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_grace_seconds: Option<u64>,
    },
    /// Dial a circuit with this id and connect it to the page server.
    OpenCircuit { circuit: String },
    /// A member's browser asks to pair: open a pairing and answer with its code.
    /// `requester` names the member and their browser, for the Mac to show or log. `member` says
    /// who the member is, for the Mac to keep with the pairing: every browser of one member is
    /// one person to the Mac's device sessions. A hub from before sessions sends no `member`, and
    /// the Mac then treats the pairing as a person of its own; a Mac from before sessions ignores
    /// it.
    StartPairing {
        request: u64,
        requester: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member: Option<MemberRef>,
    },
    /// The ids of every member of the fleet now, sent after the welcome and whenever the members
    /// change, only to a Mac whose hello lists [`FEATURE_SESSIONS`]. The Mac ends the sessions of
    /// members no longer listed (an invite was removed).
    Members { members: Vec<String> },
}

/// A member of the fleet, as the hub names them to a Mac. The Mac trusts the hub about who its
/// members are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRef {
    /// The hub's stable identifier for the member. Not a secret, and never reused for someone
    /// else.
    pub id: String,
    /// The member's name, as the hub's invite names them.
    pub name: String,
}

impl MemberRef {
    /// The member with both fields cut to [`MAX_FIELD_CHARS`] characters.
    pub fn truncated(mut self) -> Self {
        truncate(&mut self.id);
        truncate(&mut self.name);
        self
    }
}

/// Who holds a device on a Mac that keeps one person per device, as the Mac tells a hub that
/// lists [`FEATURE_SESSIONS`]. A device with no session is free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// `held`, or `waiting` while the holder is away and the session waits for them until
    /// `until`. A string, so that a hub shows a state it does not know yet.
    pub state: String,
    /// `member` (a member of the fleet, named in `member`), `local` (someone who paired at the
    /// Mac itself, never named to the hub) or `agent` (an agent, through the Mac's MCP server
    /// or the `tether` command).
    pub holder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<MemberRef>,
    /// When the session started, in seconds since 1970 by the Mac's clock.
    pub since: i64,
    /// When a waiting session ends unless its holder comes back, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
}

/// [`SessionSummary::state`] of a session whose holder is connected.
pub const SESSION_HELD: &str = "held";
/// [`SessionSummary::state`] of a session that waits for its holder.
pub const SESSION_WAITING: &str = "waiting";
/// [`SessionSummary::holder`] values.
pub const HOLDER_MEMBER: &str = "member";
pub const HOLDER_LOCAL: &str = "local";
pub const HOLDER_AGENT: &str = "agent";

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
    /// Who holds the device, from a Mac that keeps one person per device, sent only to a hub
    /// that lists [`FEATURE_SESSIONS`]. None is a free device, or a Mac that does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionSummary>,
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
        if let Some(session) = self.session.as_mut() {
            truncate(&mut session.state);
            truncate(&mut session.holder);
            session.member = session.member.take().map(MemberRef::truncated);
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
            features: Vec::new(),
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
        let load = HostMessage::Load(LoadReport {
            cpu_percent: 12.5,
            memory_percent: 61.0,
            memory_total_bytes: 17_179_869_184,
            starting_device: true,
        });
        assert_eq!(
            serde_json::to_string(&load).unwrap(),
            r#"{"type":"load","cpu_percent":12.5,"memory_percent":61.0,"memory_total_bytes":17179869184,"starting_device":true}"#
        );
        // A welcome from a hub before features, and one that lists them.
        let old: HubMessage = serde_json::from_str(
            r#"{"type":"welcome","protocol":1,"host_id":"studio-mac","host_name":"Studio Mac"}"#,
        )
        .unwrap();
        assert!(matches!(old, HubMessage::Welcome { features, .. } if features.is_empty()));
        let welcome = HubMessage::Welcome {
            protocol: 1,
            host_id: "studio-mac".into(),
            host_name: "Studio Mac".into(),
            features: vec![FEATURE_LOAD.into()],
            session_grace_seconds: None,
        };
        assert_eq!(
            serde_json::to_string(&welcome).unwrap(),
            r#"{"type":"welcome","protocol":1,"host_id":"studio-mac","host_name":"Studio Mac","features":["load"]}"#
        );
        // A later Mac's message is nothing to this hub, not an error.
        let later: HostMessage =
            serde_json::from_str(r#"{"type":"sessions","list":[1,2]}"#).unwrap();
        assert_eq!(later, HostMessage::Unknown);
        let device: DeviceSummary = serde_json::from_str(
            r#"{"id":"A","name":"Test iPhone","kind":"simulator","platform":"iOS","state":"booted"}"#,
        )
        .unwrap();
        assert_eq!(device.os_version, None);
    }

    #[test]
    fn sessions_are_optional_on_both_sides() {
        // A new Mac's hello, read as an old hub reads it (unknown fields ignored) and as a new
        // one does.
        let hello = HostMessage::Hello {
            protocol: 1,
            tether_version: "0.4.0".into(),
            features: vec![FEATURE_SESSIONS.into()],
        };
        let text = serde_json::to_string(&hello).unwrap();
        assert_eq!(
            text,
            r#"{"type":"hello","protocol":1,"tether_version":"0.4.0","features":["sessions"]}"#
        );
        let old_hello: HostMessage =
            serde_json::from_str(r#"{"type":"hello","protocol":1,"tether_version":"0.3.1"}"#)
                .unwrap();
        assert!(matches!(old_hello, HostMessage::Hello { features, .. } if features.is_empty()));

        // A new hub's welcome and pairing request carry the grace and the member; an old hub's
        // carry neither.
        let welcome: HubMessage = serde_json::from_str(
            r#"{"type":"welcome","protocol":1,"host_id":"m","host_name":"M","features":["load","sessions"],"session_grace_seconds":300}"#,
        )
        .unwrap();
        assert!(matches!(
            welcome,
            HubMessage::Welcome { session_grace_seconds: Some(300), ref features, .. }
                if features.contains(&FEATURE_SESSIONS.to_owned())
        ));
        let pairing = HubMessage::StartPairing {
            request: 4,
            requester: "Test team (Chrome on Mac)".into(),
            member: Some(MemberRef {
                id: "m-1".into(),
                name: "Test team".into(),
            }),
        };
        assert_eq!(
            serde_json::to_string(&pairing).unwrap(),
            r#"{"type":"start_pairing","request":4,"requester":"Test team (Chrome on Mac)","member":{"id":"m-1","name":"Test team"}}"#
        );
        let old_pairing: HubMessage =
            serde_json::from_str(r#"{"type":"start_pairing","request":4,"requester":"Test team"}"#)
                .unwrap();
        assert!(matches!(
            old_pairing,
            HubMessage::StartPairing { member: None, .. }
        ));

        // A device with a session, and the same device as an old Mac sends it.
        let held = DeviceSummary {
            id: "A".into(),
            name: "Test iPhone".into(),
            kind: "simulator".into(),
            platform: "iOS".into(),
            os_version: None,
            state: "booted".into(),
            session: Some(SessionSummary {
                state: SESSION_WAITING.into(),
                holder: HOLDER_MEMBER.into(),
                member: Some(MemberRef {
                    id: "m-1".into(),
                    name: "Test team".into(),
                }),
                since: 1_800_000_000,
                until: Some(1_800_000_300),
            }),
        };
        let text = serde_json::to_string(&held).unwrap();
        assert_eq!(
            text,
            r#"{"id":"A","name":"Test iPhone","kind":"simulator","platform":"iOS","state":"booted","session":{"state":"waiting","holder":"member","member":{"id":"m-1","name":"Test team"},"since":1800000000,"until":1800000300}}"#
        );
        assert_eq!(serde_json::from_str::<DeviceSummary>(&text).unwrap(), held);
        let free = DeviceSummary {
            session: None,
            ..held
        };
        assert!(!serde_json::to_string(&free).unwrap().contains("session"));
    }

    #[test]
    fn a_hub_keeps_load_percentages_in_range() {
        let report = LoadReport {
            cpu_percent: f64::NAN,
            memory_percent: 140.0,
            memory_total_bytes: 8,
            starting_device: false,
        }
        .sanitized();
        assert_eq!((report.cpu_percent, report.memory_percent), (0.0, 100.0));
    }

    #[test]
    fn truncation_keeps_whole_characters() {
        let mut text = "é".repeat(MAX_FIELD_CHARS + 5);
        truncate(&mut text);
        assert_eq!(text.chars().count(), MAX_FIELD_CHARS);
    }
}
