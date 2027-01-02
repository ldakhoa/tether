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

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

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

/// The largest control message either the hub or the Mac accepts.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// The feature a hub lists in [`HubMessage::Welcome`] when it takes [`HostMessage::Load`].
pub const FEATURE_LOAD: &str = "load";
pub const FEATURE_RUNTIMES: &str = "runtimes";
pub const FEATURE_RESCAN: &str = "rescan";
/// A disposable worker says which baseline its device was made from, and one worker of a pool
/// lists the pool's ([`HostMessage::Baselines`]). Sent only to a hub that lists it.
pub const FEATURE_BASELINES: &str = "baselines_v1";
pub const RESCAN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// The feature that says a side keeps one person per device. A Mac lists it in
/// [`HostMessage::Hello`] when it keeps device sessions; a hub lists it in [`HubMessage::Welcome`]
/// when it shows them. A Mac sends [`DeviceSummary::session`] only to a hub that lists it, and a
/// hub sends [`HubMessage::Members`] only to a Mac that lists it. A Mac whose hub does not list it
/// keeps its sessions to itself; a hub whose Mac does not list it shows no session states for
/// that Mac.
pub const FEATURE_SESSIONS: &str = "sessions";
/// The hub acknowledges member holds on this control connection after
/// applying the full inventory. Neither peer assumes support from sessions alone.
pub const FEATURE_CONFIRM_SESSIONS: &str = "confirm_sessions_v1";
/// A Mac lists it in [`HostMessage::Hello`] when it may delete idle devices. It closes such a device
/// first, which makes it unavailable, and deletes it only when the hub's answer to that report,
/// [`HubMessage::UnwantedDevices`], names it. A hub from before this answers nothing, so nothing
/// is deleted.
pub const FEATURE_UNWANTED_DEVICES: &str = "unwanted_devices_v1";
pub const FEATURE_DEVICE_AGENT: &str = "device_agent_v1";
/// A Mac lists it in [`HostMessage::Hello`] when its device agents take
/// [`crate::agent::RESTART_WITH_BUILD`]. A hub refuses that request for a Mac that does not list
/// it, before anything reaches the Mac.
pub const FEATURE_RESTART_WITH_BUILD: &str = "restart_with_build_v1";
/// The Mac takes the launch arguments and variables a hub adds to a `restart_with_build`.
pub const FEATURE_RESTART_SETTINGS: &str = "restart_settings_v1";
/// A worker lists it when its owner lets agents save the device they hold as a new version
/// ([`crate::agent::SAVE_BASELINE`]). A hub refuses that request for any other machine, before
/// anything reaches it.
pub const FEATURE_SAVE_BASELINE: &str = "save_baseline_v1";
/// Mac policy for this connection. Missing features make no isolation promise.
pub const FEATURE_AGENTS_ONLY: &str = "agents_only_v1";
pub const FEATURE_SINGLE_USE: &str = "single_use_v1";
/// A Mac that opens links and ends an app on a held device, takes a place inside an element on a
/// touch, and waits as long as a launch asks. A hub sends such a request only to a Mac that
/// lists it, and tells the person which side to update otherwise.
pub const FEATURE_APP_CONTROL: &str = "app_control_v1";
/// What a hub says when a flow needs `FEATURE_APP_CONTROL` and the Mac lacks it.
pub const APP_CONTROL_FLOW_REFUSED: &str = "This Mac is too old for the flow's open_url, terminate, launch wait or element place steps. Update Tether on the Mac. No steps ran.";
/// The same for one device step.
pub const APP_CONTROL_STEP_REFUSED: &str =
    "This Mac is too old for this device step. Update Tether on the Mac. Nothing was sent.";
/// A Mac that takes the steps of [`crate::agent::guest`] on a held device: its apps, their
/// permissions and preferences, settings, location, events, logs and crash reports. A hub sends
/// such a step only to a Mac that lists it, and says which side to update otherwise.
pub const FEATURE_GUEST_TOOLS: &str = "guest_tools_v1";
/// A Mac that takes [`crate::agent::FLOW_NETWORK`]. Whether it can cut the network of a certain
/// device is asked before a flow's first step.
pub const FEATURE_FLOW_NETWORK: &str = "flow_network_v1";

/// The feature that says a side keeps a Mac's devices within what the Mac can take: a load limit
/// on new sessions, one start at a time, and a cap on the devices agents keep running. A Mac
/// lists it in [`HostMessage::Hello`] when it applies them; a hub lists it in
/// [`HubMessage::Welcome`] when it sets them for the fleet and shows them. The welcome's
/// `load_limit_percent` and `agent_devices` count only when both sides list it, and a Mac sends
/// [`DeviceSummary::start`] only to a hub that lists it. A hub shows a Mac as over its load limit
/// only when that Mac lists it: a Mac from before it refuses nobody.
pub const FEATURE_ADMISSION: &str = "admission";

/// The feature that says a side ends a member's waiting session for the hub. A Mac lists it in
/// [`HostMessage::Hello`] when it does; a hub sends [`HubMessage::EndSession`] only to a Mac that
/// lists it, and offers End on its page only for such a Mac.
pub const FEATURE_END_SESSION: &str = "end_session";
pub const FEATURE_TRANSFER_SESSION: &str = "transfer_session";
pub const FEATURE_MANAGE_DEVICES: &str = "manage_devices";
pub const FEATURE_DISCONNECT_GRACE: &str = "disconnect_grace";
/// The feature that says a Mac takes the hub's idle limit for an agent's hold in
/// [`HubMessage::OpenAgentCircuit::idle_seconds`]. A hub sends the field only to a Mac that lists
/// it; a Mac without it ends a hold that sits idle after [`crate::agent::IDLE`], and the hub still
/// ends one earlier when its own limit is lower.
pub const FEATURE_LEASE_IDLE: &str = "lease_idle_v1";
/// A disposable worker that writes no recording and offers no live view for a hold whose holder
/// asked that nothing is kept ([`HubMessage::OpenAgentCircuit::keep_nothing`]). A hub gives such a
/// booking only a device of a Mac that lists it.
pub const FEATURE_KEEP_NOTHING: &str = "keep_nothing_v1";
/// A disposable worker without a device, whose operator lets the hub have one made for a booking.
/// It tells what it could make ([`HostMessage::Catalog`]) and makes one device
/// ([`HubMessage::CreateDevice`]). Sent only to a hub that lists it.
pub const FEATURE_CREATE_DEVICE: &str = "create_device_v1";
/// A Mac that starts a simulator with a tier and turns more features off beside it (`except` in
/// [`crate::agent::services::ServiceTier`]). A hub gives a request with `except` only to a Mac
/// that lists it.
pub const FEATURE_SERVICE_EXCEPT: &str = "service_except_v1";
/// The Mac starts its Android emulators with a service tier, of those it takes for simulators. Sent
/// only when its owner chose a tier for emulators, or for a disposable emulator.
pub const FEATURE_ANDROID_TIERS: &str = "android_tiers_v1";
/// The Mac keeps files for each device a client holds, through a lease channel
/// ([`crate::lease`]). Sent only when the Mac's owner turned files on.
pub const FEATURE_LEASE_FILES: &str = "lease_files_v1";
/// The Mac forwards ports of each device a client holds. Sent only when the owner turned it on.
pub const FEATURE_LEASE_PORTS: &str = "lease_ports_v1";
/// The Mac refuses port rules outside the ports a channel names for its pool. A hub whose pool
/// names ports gives ports only to a Mac that lists this.
pub const FEATURE_LEASE_PORT_LIST: &str = "lease_port_list_v1";
/// The host's own policy permits a private reverse rule for Metro. Availability only.
pub const FEATURE_LEASE_METRO: &str = "lease_metro_v1";
pub const METRO_PORT: u16 = 8081;
/// The Mac lends adb for each Android device a client holds. Sent only when the owner turned it
/// on.
pub const FEATURE_LEASE_ADB: &str = "lease_adb_v1";
/// The Mac runs commands in the shell of an Android emulator a client holds, once the person
/// there allowed it for the hold.
pub const FEATURE_LEASE_COMMANDS: &str = "lease_commands_v1";
/// The Mac serves the live picture of a device a client holds, and takes touches for it
/// ([`crate::lease::screen`]). Sent only when the owner turned it on.
pub const FEATURE_LEASE_SCREEN: &str = "lease_screen_v1";
/// The Mac leads the web traffic of an Android emulator a client holds through that client. Sent
/// only when the owner turned ports on and the emulator is deleted with its hold.
pub const FEATURE_LEASE_EGRESS: &str = "lease_egress_v1";
/// The feature that says a side reports, or records, what happens on a Mac as typed events
/// ([`HostMessage::Events`]). A Mac lists it in [`HostMessage::Hello`] when it can report them; a
/// hub lists it in [`HubMessage::Welcome`] only when the Mac did and it records them. A Mac sends
/// events only to a hub that lists it: a hub from before them closes the link on a message it
/// does not know.
pub const FEATURE_EVENTS: &str = "events_v1";
/// Both ends also list [`FEATURE_EVENTS`]. A worker can then ask the hub to confirm
/// processing a batch with a save outcome before removing the batch from its file.
pub const FEATURE_SAVE_RECEIPTS: &str = "save_receipts_v1";
/// The feature that says a Mac reports its policy for iOS runtimes and Android images
/// ([`HostMessage::Components`]) and answers [`HubMessage::Component`], refusing what the policy
/// does not allow. A hub lists it in its welcome only to such a Mac; without it a Mac reports
/// nothing, because an older hub closes the link on a message it does not know.
pub const FEATURE_COMPONENTS: &str = "components_v1";
/// The feature that says a Mac reports updates of Tether itself ([`HostMessage::Updates`]) and
/// answers [`HubMessage::Update`], which it refuses unless its owner started it with
/// `--hub-updates`. A hub lists it in its welcome only to such a Mac, gives out none of its
/// devices while an update holds them back, and says so with [`HubMessage::UpdateNoted`].
pub const FEATURE_UPDATES: &str = "updates_v1";
/// Listed in a hello beside [`FEATURE_UPDATES`] while an update holds the Mac's devices back, so
/// that the hub gives none out before the first report.
pub const FEATURE_UPDATING: &str = "updating";
/// The feature that says a Mac takes a still of a device's screen when the hub asks for one
/// ([`HubMessage::ScreenPreview`]). A Mac lists it in [`HostMessage::Hello`] only when its owner
/// started it with `--screen-previews`, and never when it serves agents alone; a hub asks only a
/// Mac that lists it.
pub const FEATURE_SCREEN_PREVIEWS: &str = "screen_previews_v1";

/// The load limit when nobody sets one: a Mac whose processor or memory use is over 90% takes no
/// new session.
pub const DEFAULT_LOAD_LIMIT_PERCENT: u32 = 90;

/// The most devices a hub or a Mac may let the agents keep running on one Mac.
pub const MAX_AGENT_DEVICES: u32 = 64;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeInventory {
    pub available: Vec<String>,
    pub missing: Vec<String>,
}

impl RuntimeInventory {
    pub fn bounded(mut self) -> Self {
        for (names, limit) in [(&mut self.available, 128), (&mut self.missing, 8)] {
            names.truncate(limit);
            for name in names.iter_mut() {
                truncate(name);
                name.retain(|character| !character.is_control());
            }
            names.retain(|name| !name.trim().is_empty());
        }
        self
    }
}

/// What a disposable worker actually prepared. This observation has no effect on
/// admission, device selection, or the identity of a hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerPreparation {
    pub generation: String,
    pub device: String,
    pub backend: WorkerBackend,
    pub prestarted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerBackend {
    Avd,
    AndroidContainer,
    X86sim,
}

// A malformed or newer observation must never cost a Mac its inventory.
fn preparation<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<WorkerPreparation>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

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
        /// The mark every connection of this computer shares ([`crate::machine`]), so that the
        /// hub counts one computer's load once. A Mac from before sends none, and a hub from
        /// before ignores the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
    },
    /// The Mac's devices, all of them, sent after the welcome and whenever they change.
    Devices {
        devices: Vec<DeviceSummary>,
        /// Alongside the worker's one device. Absent on earlier links and other Macs.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "preparation"
        )]
        worker: Option<WorkerPreparation>,
        /// How much runs on the Mac and what stops its next start, sent only to a hub whose
        /// welcome lists [`FEATURE_ADMISSION`]. A hub from before the limits ignores it, and a Mac
        /// from before sends none. A Mac that sends it also understands the `limits` argument of
        /// `boot_device` ([`crate::capacity::REASONS_ARGUMENT`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capacity: Option<crate::capacity::MacCapacity>,
    },
    Runtimes {
        inventory: Option<RuntimeInventory>,
    },
    /// The baselines of a disposable worker and its pool, sent when they change and only to a
    /// hub whose welcome lists [`FEATURE_BASELINES`].
    Baselines {
        report: crate::baseline::report::Report,
    },
    /// What this Mac could make for a booking, sent when it changes and only to a hub whose
    /// welcome lists [`FEATURE_CREATE_DEVICE`].
    Catalog {
        report: crate::creation::Report,
    },
    /// How far the device of [`HubMessage::CreateDevice`] for `booking` is.
    Creation {
        booking: String,
        progress: crate::creation::Progress,
    },
    /// The pairing code for the browser of [`HubMessage::StartPairing`] number `request`.
    PairingCode {
        request: u64,
        code: String,
    },
    /// Why the Mac did not open a pairing for request `request`, in a sentence for the person.
    PairingFailed {
        request: u64,
        reason: String,
    },
    /// How busy the Mac is, every [`LOAD_INTERVAL`], sent only to a hub whose welcome lists
    /// [`FEATURE_LOAD`].
    Load(LoadReport),
    /// The answer to [`HubMessage::EndSession`] number `request`: whether the session ended, and
    /// if not, why, in a sentence for the member.
    SessionEndAnswer {
        request: u64,
        ended: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The answer to [`HubMessage::ScreenPreview`] number `request`: a JPEG in base64 that
    /// [`crate::preview`] accepts, or none when the device may not be pictured now. It never says
    /// why.
    ScreenPreviewAnswer {
        request: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jpeg: Option<String>,
    },
    /// The answer to [`HubMessage::RemoveBaseline`] number `request`.
    BaselineRemoval {
        request: u64,
        answer: crate::baseline::removal::Answer,
    },
    /// What happened on the Mac since the last report, sent only to a hub whose welcome lists
    /// [`FEATURE_EVENTS`], at most [`EVENTS_PER_MESSAGE`] at a time. `dropped` counts the events
    /// that did not fit in the Mac's queue of [`EVENT_OUTBOX_LIMIT`] since the last report.
    Events {
        events: Vec<HostEvent>,
        /// A positive number local to this connection, only with [`FEATURE_SAVE_RECEIPTS`].
        /// No booking identifiers need to travel back to the worker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt: Option<u64>,
        #[serde(default, skip_serializing_if = "is_zero")]
        dropped: u32,
    },
    /// The Mac's policy for iOS runtimes and Android images and the operations a hub asked for,
    /// sent after the welcome and whenever they change, only to a hub whose welcome lists
    /// [`FEATURE_COMPONENTS`].
    Components(tether_components::Report),
    /// The answer to a [`HubMessage::Component`] that asks for a list.
    ComponentList(tether_components::ListAnswer),
    /// Whether the hub may update Tether on this Mac, and the update that runs or the last one.
    /// Sent after the welcome, whenever it changes and every few seconds while an update runs,
    /// only to a hub whose welcome lists [`FEATURE_UPDATES`].
    Updates(tether_update::Report),
    /// A message of a later version: a hub reads it as nothing. Never sent.
    #[serde(other)]
    Unknown,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// The most events a Mac keeps while it cannot send them.
pub const EVENT_OUTBOX_LIMIT: usize = 256;
/// The most events in one [`HostMessage::Events`].
pub const EVENTS_PER_MESSAGE: usize = 64;

/// What a Mac reports about itself and its devices. Each kind names a fact, never text: the
/// hub stamps the event with the Mac of the connection it came over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostEventKind {
    /// A disposable device was created for an agent.
    Provisioned,
    /// A device finished booting and waits, warm, for its first agent.
    Warmed,
    /// The warm pool started a device to replace one that was taken.
    Replenishing,
    /// A disposable device was deleted after use or when idle (`reason`, for one nobody used: one
    /// of [`RETIREMENTS`](crate::device_events::RETIREMENTS)).
    Retired,
    /// A device's cleanup could not be confirmed, so it is kept out of use.
    CleanupUnconfirmed,
    /// A started device nobody held stopped running by itself.
    Crashed,
    /// The Mac's memory pressure changed (`reason`: `normal`, `warning`, `critical`).
    WorkerPressure,
    /// The Mac's free disk space fell below 4 GiB (`count`: GiB free).
    LowDisk,
    /// Xcode's simulator service, or one simulator (`device`), has a problem Tether can name
    /// (`reason`, such as `service_not_answering`).
    SimulatorProblem,
    /// Tether ended the simulator service so that a working one starts (`reason`: why).
    SimulatorServiceRestarted,
    /// What [`Self::SimulatorProblem`] named works again.
    SimulatorRecovered,
    /// An installation a hub asked for began. For the four kinds about components, `device`
    /// holds the component's key, such as `ios-26.0`.
    ComponentStarted,
    ComponentInstalled,
    /// It failed after it began (`reason`: a [`tether_components::Reason`]).
    ComponentFailed,
    ComponentRemoved,
    /// A device takes much longer to start than devices usually do (`reason`: the stage it is
    /// in, such as `bootstatus`). Once for each start.
    BootStalled,
    /// After the Mac restarted, a worker's slot was cleared of what the last worker left there
    /// (`device`, when it left one).
    Recovered,
    /// After the Mac restarted, a worker's slot could not be cleared and waits for a person.
    RecoveryFailed,
    /// A person had a parked slot's device removed with `worker recover` or `worker empty`.
    Purged,
    /// A person asked for that, and the device could not be removed.
    PurgeFailed,
    /// What Tether controls a real device with started (`reason`: `xctest` or `hid`).
    DriverStarted,
    /// How much processor time a prepared device uses while nobody holds it (`count`: percent of
    /// one core; `reason`: the simulator's service tier).
    IdleCpu,
    /// A baseline was saved in a worker pool. For the three baseline events and the two about
    /// settling, `reason` is the baseline's `name@version`.
    BaselineSaved,
    /// A baseline was removed from a worker pool.
    BaselineRemoved,
    /// A baseline no longer fits its Mac, such as after its runtime was updated.
    BaselineStale,
    /// A started device waits until its own processes are quiet; [`More::trigger`] says what for.
    SettleStarted,
    /// That wait ended (`count`: its seconds; `reason`: `quiet`, `limit` when the device was still
    /// busy after the longest wait, or `interrupted`; the baseline is in [`More::baseline`]). Macs
    /// from before that give the baseline as the reason.
    SettleEnded,
    /// A device stopped by itself while someone held it (`reason`: `process_ended`, `disconnected`
    /// or `outside`; `count`: how often by then, when more than once).
    Lost,
    /// A device was stopped or restarted (`reason`: one of
    /// [`STOPS`](crate::device_events::STOPS); `count` as above).
    Stopped,
    /// The Mac offers a device it did not offer before (`reason`: its kind).
    Added,
    /// The Mac no longer offers a device (`reason`: its kind; [`More::trigger`], when Tether
    /// deleted it: one of [`DELETIONS`](crate::device_events::DELETIONS)).
    Removed,
    /// A device runs with another service tier than before (`reason`: the tier), or its system
    /// did not take the one asked for (`reason`: the tier and `-refused`).
    Tier,
    /// A cleanup that had failed was tried again and failed again (`count`: the attempts so far;
    /// `reason`: how long the device waits already, such as `waiting-90m`).
    CleanupRetried,
    /// A cleanup that had failed succeeded (`count` and `reason` as above).
    CleanupRecovered,
    /// Tether no longer tries: only a person can help (`count` and `reason` as above).
    CleanupAbandoned,
    /// A lab phone was cleaned after a hold (`reason`: `complete`, or `apps_missing` when apps of
    /// its enrollment are gone; [`More::counts`]: `removed` and `missing` apps). Every time,
    /// whether or not an attempt failed before.
    PhoneCleaned,
    /// The supervisor of a worker pool compared its slots with what runs (`reason`: `start` or
    /// `repair`; [`More::counts`]: `kept`, `retired`, `repaired` and `left` for a person).
    Reconciled,
    /// One clean-up over a pool's slots ended (`reason`: `recover`, `empty` or `start`;
    /// [`More::counts`]: `removed`, `failed` and `kept`).
    CleanupFinished,
    /// A pool has had fewer started devices of a baseline than its workers file asks for, for
    /// longer than they usually take (`reason`: why, in the supervisor's own word, such as
    /// `limit_memory`; `count`: how many are missing).
    TargetMissed,
    /// What [`Self::TargetMissed`] named is over (`reason`: `met`, or `not_wanted` when the file
    /// or a drain no longer asks for the devices).
    TargetMet,
    /// A device is in a pool slot and no record says who made it.
    DeviceForeign,
    /// A pool device runs, stopped or went away, and neither its worker nor the supervisor did it
    /// (`reason`: `running`, `stopped` or `missing`).
    DeviceForeignState,
    /// What one of the two kinds above named is over.
    DeviceForeignEnded,
    /// The cleanup after a hold takes much longer than cleanups usually do (`reason`: what it
    /// waits for, `calls`, `cleanup`, `shutdown` or `delete`). Once for each cleanup.
    CleanupStalled,
    /// Making a device takes much longer than usual (`reason`: `create` or `clone`). Once for each
    /// device; it has no ID yet.
    CreationStalled,
    /// Saving a held device as a new version ended (`reason`: `saved`, or why it was not, such as
    /// `name_taken`; [`More::baseline`], [`More::save`] and, once saved, [`More::digest`]).
    BaselineSaveEnded,
    /// The Mac does not trust something of its own and does not use it (`reason`: one of
    /// [`REFUSALS`](crate::device_events::REFUSALS)). Once, and again only after
    /// [`Self::HostRefusalEnded`]. It never says what the Mac found there.
    HostRefused,
    /// What [`Self::HostRefused`] named is as it should be again (`reason` as there).
    HostRefusalEnded,
    /// The Mac's owner changed settings since the Mac was last connected ([`More::keys`]: their
    /// names; `count`: how many).
    SettingsChanged,
    /// A kind from a later version: the hub ignores it.
    #[serde(other)]
    Unknown,
}

/// One thing that happened on a Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEvent {
    pub event: HostEventKind,
    /// When it happened, in seconds since 1970, by the Mac's clock.
    pub at: i64,
    /// The device it is about, by the Mac's device ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// A short code that says more, such as `critical` or a tier's name: letters, digits, `-`
    /// and `_`, at most 32 of them, or a baseline's `name@version` where the event is about one.
    /// Anything else is left out by the hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A number that says more, such as the GiB free on the disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// What only some events have. A hub from before it reads the rest of the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<Box<More>>,
}

impl HostEvent {
    /// Only batches containing a save answer need a round trip to the hub.
    pub fn ends_save(&self) -> bool {
        self.event == HostEventKind::BaselineSaveEnded
    }

    /// `event` at `at`, in seconds since 1970, with nothing else said yet.
    pub fn new(event: HostEventKind, at: i64) -> Self {
        Self {
            event,
            at,
            device: None,
            reason: None,
            count: None,
            more: None,
        }
    }
}

/// The most entries of [`More::counts`] a hub keeps.
pub const COUNTS_LIMIT: usize = 8;

/// The most entries of [`More::keys`] a hub keeps.
pub const KEYS_LIMIT: usize = 32;

/// The rest of an event that waited in a file (see [`crate::spool`]) or is about a worker pool.
/// Ids, slot numbers and short codes only: never a path or a name a person gave a device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct More {
    /// Names the event wherever it is sent again, so that a hub keeps it once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The worker pool, by a random id. Any of the pool's workers may bring the event, so the
    /// Mac it came over says nothing about the slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// The slot of the pool's workers file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
    /// A baseline's `name@version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    /// Numbers by a short code, at most [`COUNTS_LIMIT`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub counts: std::collections::BTreeMap<String, u32>,
    /// Names of settings, never their values, at most [`KEYS_LIMIT`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    /// The hub's own id of a save, as it came with the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save: Option<String>,
    /// The digest of the version a save made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The hub's own word for the request this comes from
    /// ([`HubMessage::RemoveBaseline::asked`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    /// What set it off, as a short code, where `reason` already says something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

/// What a [`More::id`] and a [`More::pool`] look like: letters, digits and `-`, at most 64.
pub fn event_word(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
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
    Rescan,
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
        /// The fleet's load limit: a Mac whose processor or memory use is over this percentage
        /// takes no new session. `0` turns the limit off. Sent by a hub that lists
        /// [`FEATURE_ADMISSION`]; a Mac without it keeps its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        load_limit_percent: Option<u32>,
        /// How many devices the agents may keep running on each Mac of the fleet, an Android
        /// emulator counting as two. Sent by a hub that lists [`FEATURE_ADMISSION`] and was given
        /// a number; without it each Mac uses its own (half its memory in GB, from 1 to 8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_devices: Option<u32>,
    },
    /// Dial a circuit with this id and connect it to the page server.
    OpenCircuit {
        circuit: String,
    },
    OpenAgentCircuit {
        circuit: String,
        device: String,
        #[serde(default)]
        library_transfers: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch_edge: Option<u32>,
        /// How long the hold may sit without a request before the Mac lets the device go, in
        /// seconds. Sent only to a Mac that lists [`FEATURE_LEASE_IDLE`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idle_seconds: Option<u64>,
        /// Whether the holder asked that nothing of the hold is kept. Sent only to a Mac that
        /// lists [`FEATURE_KEEP_NOTHING`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_nothing: bool,
    },
    /// Dial circuit `circuit` and serve the lease channel of the hold on agent circuit
    /// `agent_circuit` on it, doing only what `allow` names. Sent only to a Mac whose hello lists
    /// a lease feature; a Mac from before ignores it, and the hub's claim times out.
    OpenLeaseChannel {
        circuit: String,
        agent_circuit: String,
        #[serde(deserialize_with = "crate::lease::known_features")]
        allow: Vec<crate::lease::Feature>,
        /// The only ports of the device that port rules on this channel may use, when the Mac's
        /// pool names them. Only a Mac that lists [`FEATURE_LEASE_PORT_LIST`] is given ports then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ports: Option<crate::lease::port_list::PortList>,
    },
    /// Dial circuit `circuit` and serve the screen of the hold on agent circuit `agent_circuit`
    /// on it ([`crate::lease::screen`]): H.264, or JPEG pictures at `jpeg_fps`. Sent only to a
    /// Mac whose hello lists [`FEATURE_LEASE_SCREEN`].
    OpenLeaseScreen {
        circuit: String,
        agent_circuit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jpeg_fps: Option<u8>,
    },
    /// A member's browser asks to pair: open a pairing and answer with its code.
    /// `requester` names the member and their browser, for the Mac to show or log. `member` says
    /// who the member is, for the Mac to keep with the pairing: every browser of one member is
    /// one person to the Mac's device sessions. A hub from before sessions sends no `member`, and
    /// a current Mac then refuses the pairing; a Mac from before sessions ignores the field.
    StartPairing {
        request: u64,
        requester: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        member: Option<MemberRef>,
    },
    /// The ids of every member of the fleet now, sent after the welcome and whenever the members
    /// change, only to a Mac whose hello lists [`FEATURE_SESSIONS`]. The Mac ends the sessions of
    /// members no longer listed (an invite was removed).
    Members {
        members: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        administrators: Vec<String>,
    },
    /// Full replacement, including an empty list when no member hold qualifies.
    ConfirmedSessions {
        sessions: Vec<ConfirmedSession>,
    },
    /// The virtual devices a report calls unavailable that nobody holds or waits for at the hub: a
    /// full replacement, in answer to a [`HostMessage::Devices`] with an unavailable virtual device.
    /// Sent only to a Mac whose hello lists [`FEATURE_UNWANTED_DEVICES`].
    UnwantedDevices {
        devices: Vec<String>,
    },
    DisconnectGrace {
        seconds: u64,
    },
    /// The hub finished handling this report, including storing any recognized
    /// save outcomes. The booking receipt alone tells the caller whether a save worked.
    SaveReceipt {
        receipt: u64,
    },
    /// List, install or remove iOS runtimes and Android images. Sent only to a Mac whose hello
    /// lists [`FEATURE_COMPONENTS`]. An installation's result comes with
    /// [`HostMessage::Components`], on this connection or a later one.
    Component(tether_components::Request),
    /// Install this version of Tether. Sent only to a Mac whose hello lists [`FEATURE_UPDATES`];
    /// what comes of it is in [`HostMessage::Updates`], on this connection or a later one.
    Update(tether_update::Request),
    /// The answer to a [`HostMessage::Updates`] with an update.
    UpdateNoted(tether_update::Noted),
    /// Make the device `entry` for `booking` and start it with `service_tier`. Sent only to a Mac
    /// whose hello lists [`FEATURE_CREATE_DEVICE`], which holds it to its operator's rules and
    /// answers with [`HostMessage::Creation`].
    CreateDevice {
        booking: String,
        entry: crate::creation::Entry,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_tier: Option<serde_json::Value>,
    },
    /// Nobody wants the device of `booking` any more: stop making it, or take it away.
    CancelCreation {
        booking: String,
    },
    /// A member asks, from the hub's page, to end their waiting session on device `device`.
    /// Sent only to a Mac whose hello lists [`FEATURE_END_SESSION`]. The Mac ends it only when
    /// the session is member `member`'s, and answers [`HostMessage::SessionEndAnswer`].
    EndSession {
        request: u64,
        member: String,
        device: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<SessionTarget>,
    },
    TransferSession {
        request: u64,
        administrator: MemberRef,
        device: String,
        session: String,
        replacement: String,
    },
    /// Take one still of device `device` and answer [`HostMessage::ScreenPreviewAnswer`]. Sent
    /// only to a Mac whose hello lists [`FEATURE_SCREEN_PREVIEWS`].
    ScreenPreview {
        request: u64,
        device: String,
    },
    /// An administrator asks to remove the version `baseline` from the pool of this worker, which
    /// answers [`HostMessage::BaselineRemoval`]. Sent only to a worker whose report says that its
    /// pool allows it ([`crate::baseline::report::Report::removes`]). `asked` is a random word:
    /// the event of the removal brings it back, and only the hub knows whose request it was.
    RemoveBaseline {
        request: u64,
        baseline: String,
        asked: String,
    },
    /// The kinds of device that bookings asked for often within a day and that nobody offers, in
    /// place of the list before. Sent only to a worker of a pool that learns from them
    /// ([`crate::baseline::report::Report::learns`]), one for the pool. No answer.
    AskedKinds {
        kinds: Vec<crate::baseline::kinds::AskedKind>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTarget {
    pub id: String,
    pub administrator: bool,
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

/// A Mac must match all three fields against its still-live local hold.
/// An acknowledgement never creates a hold or permits a takeover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedSession {
    pub device: String,
    pub member: String,
    pub session: String,
}

/// Who holds a device on a Mac that keeps one person per device, as the Mac tells a hub that
/// lists [`FEATURE_SESSIONS`]. A device with no session is free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation: Option<String>,
    /// Fresh success marker for a reinstall of the same archive on one grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_event: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// Public catalog identity of a disposable guest. Never an SDK path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_image: Option<String>,
    /// Confirmed device features. Absence is an empty set on older Macs.
    #[serde(
        default,
        skip_serializing_if = "crate::device_filter::DeviceCapabilities::is_empty"
    )]
    pub capabilities: crate::device_filter::DeviceCapabilities,
    pub state: String,
    /// Who holds the device, from a Mac that keeps one person per device, sent only to a hub
    /// that lists [`FEATURE_SESSIONS`]. None is a free device, or a Mac that does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionSummary>,
    /// A start of this device that waits for its turn, sent only to a hub that lists
    /// [`FEATURE_ADMISSION`]. None when the device is not waiting to start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<StartSummary>,
    /// The device's model, "iPhone 17 Pro", for people to find it by. A hub from before ignores
    /// it, and a Mac from before sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Why the device cannot be used now, in the Mac's words, while its state is `unavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    /// An enrolled lab phone's tags and state, sent only between a Mac and a hub that both list
    /// [`crate::lab::FEATURE_LAB_DEVICES`]. None for every other device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lab: Option<crate::lab::LabSummary>,
    /// The tags the Mac gives the device in its own settings ([`crate::mac`]): the Mac's
    /// statement, which a hub from before ignores.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// What the Mac measured of the device, sent by a Mac that lists
    /// [`crate::device_traits::FEATURE_DEVICE_TRAITS`]. A trait it did not measure is absent.
    #[serde(
        default,
        skip_serializing_if = "crate::device_traits::DeviceTraits::is_empty"
    )]
    pub traits: crate::device_traits::DeviceTraits,
}

/// A start that waits on a Mac that starts one device at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartSummary {
    /// Why it waits: [`START_AFTER_ANOTHER`], [`START_LOW_MEMORY`] or a limit of the Mac
    /// ([`crate::capacity::StartLimit::reason`]). A string, so that a hub shows a reason it does
    /// not know yet.
    pub reason: String,
    /// When it starts anyway if it is still waiting, in seconds since 1970 by the Mac's clock.
    pub until: i64,
}

/// [`StartSummary::reason`]: another device is starting on the Mac.
pub const START_AFTER_ANOTHER: &str = "another_starting";
/// [`StartSummary::reason`]: the Mac is critically short of memory.
pub const START_LOW_MEMORY: &str = "low_memory";

/// Opaque keys must fit the report exactly. A truncated prefix can refer
/// to another device, member or grant. Display labels are independently bounded.
fn exact_key(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.chars().count() <= MAX_FIELD_CHARS
        && !value.chars().any(char::is_control)
}

/// An agent dispatch also has a byte limit independent of character count.
pub fn agent_device_id(value: &str) -> bool {
    value.len() <= 256 && exact_key(value)
}

/// Apply on the reporting Mac and again on the receiving hub. The local
/// registry rejects case collisions across all providers, including USB.
/// Compare every ID before the row limit, and never let filtering turn an
/// invalid single-use inventory into an offer for just one of its devices.
pub fn bounded_inventory(devices: Vec<DeviceSummary>, single_use: bool) -> Vec<DeviceSummary> {
    if single_use && devices.len() != 1 {
        return Vec::new();
    }
    let mut unique = HashMap::new();
    for row in &devices {
        unique
            .entry(row.id.to_lowercase())
            .and_modify(|one| *one = false)
            .or_insert(true);
    }
    devices
        .into_iter()
        .take(MAX_DEVICES)
        .filter(|row| {
            exact_key(&row.id)
                && unique[&row.id.to_lowercase()]
                && row.session.as_ref().is_none_or(|hold| {
                    hold.id.as_deref().is_none_or(exact_key)
                        && hold
                            .member
                            .as_ref()
                            .is_none_or(|member| exact_key(&member.id))
                })
        })
        .map(|mut row| {
            if !single_use
                || row
                    .worker_image
                    .as_deref()
                    .is_some_and(|id| !valid_catalog_image(&row.kind, &row.platform, id))
            {
                row.worker_image = None;
            }
            row.truncated()
        })
        .collect()
}

/// Public provider identifiers shared by disposable-device discovery and
/// local baseline selection. Never shorten an image into a different one.
pub fn valid_catalog_image(kind: &str, platform: &str, id: &str) -> bool {
    let version = |s: &str| !s.is_empty() && s.len() <= 3 && s.bytes().all(|c| c.is_ascii_digit());
    match (kind, platform) {
        ("simulator", "iOS" | "iPadOS") => {
            let Some(raw) = id.strip_prefix("com.apple.CoreSimulator.SimRuntime.iOS-") else {
                return false;
            };
            (2..=3).contains(&raw.split('-').count()) && raw.split('-').all(version)
        }
        ("emulator", "android" | "Android") => {
            let Some(raw) = id.strip_prefix("android-") else {
                return false;
            };
            let mut parts = raw.split('.');
            parts.next().is_some_and(version)
                && matches!(
                    parts.next(),
                    Some(
                        "default"
                            | "google_apis"
                            | "google_apis_playstore"
                            | "aosp_atd"
                            | "google_atd"
                    )
                )
                && matches!(
                    parts.next(),
                    Some("arm64-v8a" | "x86_64" | "x86" | "armeabi-v7a")
                )
                && parts.next().is_none()
        }
        _ => false,
    }
}

impl DeviceSummary {
    /// Whether two reports with one id are of the same device: nothing a client chose it by has
    /// changed. What it is doing, and who holds it, may differ.
    pub fn same_device(&self, other: &Self) -> bool {
        self.id == other.id
            && self.kind == other.kind
            && self.platform == other.platform
            && self.os_version == other.os_version
            && self.worker_image == other.worker_image
            && self.model == other.model
            && self.name == other.name
            // The architecture is compared once, with the measured traits.
            && self.capabilities.same_except(
                &other.capabilities,
                &[crate::device_filter::ARM64_ONLY, crate::device_filter::X86_ONLY],
            )
            && self.traits.compatible(&other.traits)
            && self.lab.as_ref().map(|lab| &lab.tags) == other.lab.as_ref().map(|lab| &lab.tags)
    }

    /// Limit descriptive fields only after verifying the original keys.
    fn truncated(mut self) -> Self {
        self.service_tier = self.service_tier.filter(|tier| {
            self.kind == "simulator"
                && self.state == "booted"
                && matches!(tier.as_str(), "lean" | "slim" | "reduced")
        });
        for field in [
            &mut self.name,
            &mut self.kind,
            &mut self.platform,
            &mut self.state,
        ] {
            truncate(field);
        }
        for text in [
            &mut self.os_version,
            &mut self.model,
            &mut self.unavailable_reason,
        ]
        .into_iter()
        .flatten()
        {
            truncate(text);
        }
        if let Some(session) = self.session.as_mut() {
            session.installation = session.installation.take().filter(|value| {
                session.holder == HOLDER_MEMBER && session.id.is_some() && value.len() <= 84
            });
            if session.installation.is_none() {
                session.installation_event = None;
            }
            truncate(&mut session.state);
            truncate(&mut session.holder);
            if let Some(member) = &mut session.member {
                truncate(&mut member.name);
            }
        }
        if let Some(start) = self.start.as_mut() {
            truncate(&mut start.reason);
        }
        self.tags = crate::mac::bounded_tags(self.tags);
        self.traits = self.traits.bounded();
        self
    }
}

/// Cuts `text` to [`MAX_FIELD_CHARS`] characters.
pub fn truncate(text: &mut String) {
    if let Some((index, _)) = text.char_indices().nth(MAX_FIELD_CHARS) {
        text.truncate(index);
    }
}

/// Reject oversized frames as soon as the header arrives. Apply the same
/// cap to a complete message split across multiple legal frames.
pub(crate) fn socket_limits(message: usize, write: usize) -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(64 * 1024)
        .write_buffer_size(0)
        .max_write_buffer_size(write)
        .max_message_size(Some(message))
        .max_frame_size(Some(message))
}

/// Both ends of every byte-stream circuit use bounded binary messages.
/// Flush each chunk immediately so a slow reader holds back the writer.
/// The application inside the circuit may have larger messages of its own.
pub fn websocket_config() -> WebSocketConfig {
    socket_limits(MAX_CIRCUIT_CHUNK, 4 * MAX_CIRCUIT_CHUNK)
}

/// Control JSON is sent as one frame. Tungstenite checks the entire encoded
/// frame against the write buffer, including its 10-byte header at this size
/// and the four-byte mask on frames sent by the Mac.
pub fn control_socket_config(role: Role) -> WebSocketConfig {
    let header = match role {
        Role::Client => 14,
        Role::Server => 10,
    };
    socket_limits(MAX_MESSAGE_BYTES, MAX_MESSAGE_BYTES + header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_preparation_is_optional_and_unknown_reports_leave_inventory_intact() {
        let previous = serde_json::json!({"type":"devices","devices":[]});
        let mut report = previous.clone();
        let prepared = WorkerPreparation {
            generation: "3da4726c-dda1-40c7-a3c2-c676c8bb70b4".into(),
            device: "d-1".into(),
            backend: WorkerBackend::AndroidContainer,
            prestarted: true,
        };
        report["worker"] = serde_json::to_value(&prepared).unwrap();
        assert!(
            matches!(serde_json::from_value(report.clone()), Ok(HostMessage::Devices {
            worker: Some(observation), ..
        }) if observation == prepared)
        );
        report["worker"]["backend"] = serde_json::json!("future");
        for value in [
            previous.clone(),
            report,
            serde_json::json!({"type":"devices","devices":[],"worker":true}),
        ] {
            let decoded: HostMessage = serde_json::from_value(value).unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap(), previous);
        }
    }

    #[test]
    fn old_agent_circuits_do_not_advertise_larger_frames() {
        let message = r#"{"type":"open_agent_circuit","circuit":"test","device":"phone"}"#;
        assert!(matches!(
            serde_json::from_str::<HubMessage>(message).unwrap(),
            HubMessage::OpenAgentCircuit {
                watch_edge: None,
                ..
            }
        ));
    }

    #[test]
    fn messages_have_a_stable_json_shape() {
        let hello = HostMessage::Hello {
            protocol: 1,
            tether_version: "0.3.1".into(),
            features: Vec::new(),
            machine: None,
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
            load_limit_percent: None,
            agent_devices: None,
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
            machine: None,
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
            worker_image: None,
            service_tier: None,
            capabilities: Default::default(),
            state: "booted".into(),
            session: Some(SessionSummary {
                installation: None,
                installation_event: None,
                id: None,
                state: SESSION_WAITING.into(),
                holder: HOLDER_MEMBER.into(),
                member: Some(MemberRef {
                    id: "m-1".into(),
                    name: "Test team".into(),
                }),
                since: 1_800_000_000,
                until: Some(1_800_000_300),
            }),
            start: None,
            model: None,
            unavailable_reason: None,
            lab: None,
            tags: Vec::new(),
            traits: Default::default(),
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
    fn admission_is_optional_on_both_sides() {
        // A new hub's welcome sets the fleet's limits; an old hub's welcome sets none, and a new
        // Mac keeps its own.
        let welcome = HubMessage::Welcome {
            protocol: 1,
            host_id: "m".into(),
            host_name: "M".into(),
            features: vec![FEATURE_SESSIONS.into(), FEATURE_ADMISSION.into()],
            session_grace_seconds: Some(300),
            load_limit_percent: Some(80),
            agent_devices: Some(2),
        };
        let text = serde_json::to_string(&welcome).unwrap();
        assert_eq!(
            text,
            r#"{"type":"welcome","protocol":1,"host_id":"m","host_name":"M","features":["sessions","admission"],"session_grace_seconds":300,"load_limit_percent":80,"agent_devices":2}"#
        );
        assert_eq!(serde_json::from_str::<HubMessage>(&text).unwrap(), welcome);
        let old: HubMessage = serde_json::from_str(
            r#"{"type":"welcome","protocol":1,"host_id":"m","host_name":"M","features":["sessions"],"session_grace_seconds":300}"#,
        )
        .unwrap();
        assert!(matches!(
            old,
            HubMessage::Welcome {
                load_limit_percent: None,
                agent_devices: None,
                ..
            }
        ));

        // A device waiting to start, and how an old hub reads it: the fields it does not know are
        // ignored.
        let waiting = DeviceSummary {
            id: "A".into(),
            name: "Test iPhone".into(),
            kind: "simulator".into(),
            platform: "iOS".into(),
            os_version: Some("26.0".into()),
            worker_image: None,
            service_tier: None,
            capabilities: Default::default(),
            state: "shutdown".into(),
            session: None,
            start: Some(StartSummary {
                reason: START_AFTER_ANOTHER.into(),
                until: 1_800_000_060,
            }),
            model: None,
            unavailable_reason: None,
            lab: None,
            tags: Vec::new(),
            traits: Default::default(),
        };
        let text = serde_json::to_string(&waiting).unwrap();
        assert_eq!(
            text,
            r#"{"id":"A","name":"Test iPhone","kind":"simulator","platform":"iOS","os_version":"26.0","state":"shutdown","start":{"reason":"another_starting","until":1800000060}}"#
        );
        #[derive(Deserialize)]
        struct OldDevice {
            id: String,
            state: String,
        }
        let old: OldDevice = serde_json::from_str(&text).unwrap();
        assert_eq!((old.id.as_str(), old.state.as_str()), ("A", "shutdown"));
        let not_waiting = DeviceSummary {
            start: None,
            ..waiting
        };
        assert!(
            !serde_json::to_string(&not_waiting)
                .unwrap()
                .contains("start")
        );
    }

    #[test]
    fn device_capabilities_round_trip_across_older_peers() {
        let legacy =
            r#"{"id":"A","name":"Test","kind":"emulator","platform":"Android","state":"shutdown"}"#;
        let mut device: DeviceSummary = serde_json::from_str(legacy).unwrap();
        assert!(device.capabilities.is_empty());
        assert_eq!(serde_json::to_string(&device).unwrap(), legacy);
        device.capabilities = vec!["logs".into(), "rotation".into()].into();
        let text = serde_json::to_string(&device).unwrap();
        assert_eq!(
            serde_json::from_str::<DeviceSummary>(&text).unwrap(),
            device
        );
        #[derive(Deserialize)]
        struct OldDevice {
            id: String,
            state: String,
        }
        let old: OldDevice = serde_json::from_str(&text).unwrap();
        assert_eq!((old.id.as_str(), old.state.as_str()), ("A", "shutdown"));
    }

    #[test]
    fn a_devices_model_and_reason_are_optional_on_both_sides() {
        // A new Mac sends both; an old hub reads the device as before.
        let unavailable = DeviceSummary {
            id: "A".into(),
            name: "Test iPhone".into(),
            kind: "physical".into(),
            platform: "iOS".into(),
            os_version: None,
            worker_image: None,
            service_tier: None,
            capabilities: Default::default(),
            state: "unavailable".into(),
            session: None,
            start: None,
            model: Some("iPhone 17 Pro".into()),
            unavailable_reason: Some("Device is locked".into()),
            lab: None,
            tags: Vec::new(),
            traits: Default::default(),
        };
        let text = serde_json::to_string(&unavailable).unwrap();
        assert_eq!(
            text,
            r#"{"id":"A","name":"Test iPhone","kind":"physical","platform":"iOS","state":"unavailable","model":"iPhone 17 Pro","unavailable_reason":"Device is locked"}"#
        );
        #[derive(Deserialize)]
        struct OldDevice {
            name: String,
            state: String,
        }
        let old: OldDevice = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (old.name.as_str(), old.state.as_str()),
            ("Test iPhone", "unavailable")
        );
        // An old Mac sends neither; a new hub reads none.
        let from_old: DeviceSummary = serde_json::from_str(
            r#"{"id":"A","name":"Test iPhone","kind":"physical","platform":"iOS","state":"unavailable"}"#,
        )
        .unwrap();
        assert_eq!((from_old.model, from_old.unavailable_reason), (None, None));
        // Both are cut like every other field.
        let long = DeviceSummary {
            model: Some("x".repeat(500)),
            unavailable_reason: Some("y".repeat(500)),
            ..unavailable
        }
        .truncated();
        assert_eq!(long.model.unwrap().chars().count(), MAX_FIELD_CHARS);
        assert_eq!(
            long.unavailable_reason.unwrap().chars().count(),
            MAX_FIELD_CHARS
        );
    }

    #[test]
    fn ending_a_session_from_the_hub_is_optional_on_both_sides() {
        let ask = HubMessage::EndSession {
            target: None,
            request: 7,
            member: "m_abc".into(),
            device: "A".into(),
        };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"type":"end_session","request":7,"member":"m_abc","device":"A"}"#
        );
        let answer = HostMessage::SessionEndAnswer {
            request: 7,
            ended: false,
            reason: Some("That session is not yours.".into()),
        };
        assert_eq!(
            serde_json::to_string(&answer).unwrap(),
            r#"{"type":"session_end_answer","request":7,"ended":false,"reason":"That session is not yours."}"#
        );
        // A hub that does not know the answer reads it as nothing; a Mac that does not know the
        // question never gets it, since the hub sends it only to a Mac that lists the feature.
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        #[allow(dead_code)]
        enum OldHostMessage {
            Hello,
            #[serde(other)]
            Unknown,
        }
        assert!(matches!(
            serde_json::from_str::<OldHostMessage>(
                r#"{"type":"session_end_answer","request":7,"ended":true}"#
            )
            .unwrap(),
            OldHostMessage::Unknown
        ));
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

    fn guest(id: &str) -> DeviceSummary {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "guest", "kind": "emulator", "platform": "android", "state": "booted"
        }))
        .unwrap()
    }

    #[test]
    fn worker_images_require_a_single_use_provider_and_a_public_catalog_id() {
        let announced = |image: &str, single: bool, kind: &str, platform: &str| {
            let mut value = serde_json::to_value(guest("test")).unwrap();
            value["kind"] = serde_json::json!(kind);
            value["platform"] = serde_json::json!(platform);
            value["worker_image"] = serde_json::json!(image);
            let row = serde_json::from_value(value).unwrap();
            let bounded = bounded_inventory(vec![row], single);
            assert_eq!(bounded.len(), 1);
            serde_json::to_value(&bounded[0]).unwrap()["worker_image"].clone()
        };
        let android = "android-35.google_apis.arm64-v8a";
        let ios = "com.apple.CoreSimulator.SimRuntime.iOS-27-0";
        assert_eq!(announced(android, true, "emulator", "android"), android);
        assert_eq!(announced(ios, true, "simulator", "iOS"), ios);
        for bad in [
            ios,
            "/private/data",
            "android-35.arm64-v8a",
            "android-35..x86_64",
            "android-35.google_apis.arm64-v8a.extra",
            "android-35.a/../b.x86_64",
            "android-35.test.arm64-v8a\n",
        ] {
            assert!(announced(bad, true, "emulator", "android").is_null());
        }
        assert!(announced(android, false, "emulator", "android").is_null());
        assert!(announced(android, true, "physical", "android").is_null());
        assert!(announced(android, true, "simulator", "iOS").is_null());
        assert!(
            announced(
                "com.apple.CoreSimulator.SimRuntime.iOS-27-my-name",
                true,
                "simulator",
                "iOS"
            )
            .is_null()
        );
    }

    #[test]
    fn a_collision_past_the_inventory_limit_cannot_publish_an_alias() {
        let mut rows: Vec<_> = (0..MAX_DEVICES)
            .map(|n| guest(&format!("phone-{n}")))
            .collect();
        rows.push(guest("PHONE-0"));
        let actual = bounded_inventory(rows, false);
        assert_eq!(actual.len(), MAX_DEVICES - 1);
        assert_eq!(actual[0].id, "phone-1");
        let collision = [
            guest("École"),
            guest("école"),
            guest("ÉCOLE"),
            guest("external"),
        ];
        assert_eq!(
            bounded_inventory(collision.to_vec(), false),
            vec![guest("external")]
        );
        // A single-use host cannot turn a multiple-device report into
        // apparently valid supply by hiding a conflicting or invalid row.
        assert!(bounded_inventory(collision.to_vec(), true).is_empty());
        assert!(bounded_inventory(vec![guest("a"), guest("")], true).is_empty());
    }

    #[test]
    fn report_limits_never_shorten_an_exact_identity_or_free_a_bad_hold() {
        let good = "x".repeat(MAX_FIELD_CHARS);
        let too_long = format!("{good}1");
        let mut normal = guest(&good);
        normal.name = too_long.clone();
        let mut expected = normal.clone();
        expected.name = good.clone();
        let input = vec![
            guest(""),
            guest(" "),
            guest("a\nb"),
            guest(" phone"),
            guest(&too_long),
            normal,
        ];
        assert_eq!(bounded_inventory(input, false), vec![expected]);
        for (session, owner) in [
            ("hold", &too_long[..]),
            (&too_long[..], "member"),
            ("", "member"),
            ("hold", ""),
        ] {
            let mut held = guest("phone");
            held.session = Some(SessionSummary {
                id: Some(session.into()),
                installation: None,
                installation_event: None,
                holder: HOLDER_MEMBER.into(),
                state: SESSION_HELD.into(),
                member: Some(MemberRef {
                    id: owner.into(),
                    name: "QA".into(),
                }),
                since: 1,
                until: None,
            });
            assert!(bounded_inventory(vec![held], false).is_empty());
        }
        let mut legacy = guest("old");
        legacy.session = Some(SessionSummary {
            id: None,
            installation: None,
            installation_event: None,
            holder: HOLDER_AGENT.into(),
            state: SESSION_HELD.into(),
            member: None,
            since: 1,
            until: None,
        });
        assert_eq!(bounded_inventory(vec![legacy.clone()], false), vec![legacy]);
    }

    #[test]
    fn truncation_keeps_whole_characters() {
        let mut text = "é".repeat(MAX_FIELD_CHARS + 5);
        truncate(&mut text);
        assert_eq!(text.chars().count(), MAX_FIELD_CHARS);
    }

    #[test]
    fn the_idle_limit_is_additive_on_the_agent_circuit() {
        // A hub from before the field sends none, and a Mac reads that as "no limit given".
        let old = r#"{"type":"open_agent_circuit","circuit":"c","device":"phone"}"#;
        assert!(matches!(
            serde_json::from_str::<HubMessage>(old).unwrap(),
            HubMessage::OpenAgentCircuit {
                idle_seconds: None,
                ..
            }
        ));
        let mut message: HubMessage = serde_json::from_str(old).unwrap();
        assert!(
            !serde_json::to_string(&message)
                .unwrap()
                .contains("idle_seconds")
        );
        if let HubMessage::OpenAgentCircuit { idle_seconds, .. } = &mut message {
            *idle_seconds = Some(90);
        }
        let text = serde_json::to_string(&message).unwrap();
        assert!(text.contains(r#""idle_seconds":90"#), "{text}");
        assert_eq!(serde_json::from_str::<HubMessage>(&text).unwrap(), message);
    }

    #[test]
    fn keeping_nothing_is_additive_on_the_agent_circuit() {
        let old = r#"{"type":"open_agent_circuit","circuit":"c","device":"phone"}"#;
        let mut message: HubMessage = serde_json::from_str(old).unwrap();
        assert!(
            !serde_json::to_string(&message)
                .unwrap()
                .contains("keep_nothing")
        );
        let HubMessage::OpenAgentCircuit { keep_nothing, .. } = &mut message else {
            panic!("another message");
        };
        assert!(!std::mem::replace(keep_nothing, true));
        let text = serde_json::to_string(&message).unwrap();
        assert!(text.contains(r#""keep_nothing":true"#), "{text}");
        assert_eq!(serde_json::from_str::<HubMessage>(&text).unwrap(), message);
    }

    #[test]
    fn a_device_is_the_same_while_nothing_a_client_chose_it_by_changes() {
        let row = |change: serde_json::Value| -> DeviceSummary {
            let mut row = serde_json::json!({
                "id": "a", "name": "Test iPhone", "kind": "simulator", "platform": "iOS",
                "state": "booted", "lab": {"tags": ["ci"], "state": "ready"},
            });
            for (key, value) in change.as_object().unwrap() {
                row[key] = value.clone();
            }
            serde_json::from_value(row).unwrap()
        };
        let first = row(serde_json::json!({}));
        for same in [
            serde_json::json!({"state": "shutdown"}),
            serde_json::json!({"lab": {"tags": ["ci"], "state": "held"}}),
            // Measured once it ran, with the capability that follows from it.
            serde_json::json!({"traits": {"abi": ["arm64-v8a"], "gpu": "hardware"},
                "capabilities": [crate::device_filter::ARM64_ONLY]}),
        ] {
            assert!(first.same_device(&row(same)));
        }
        let measured = |gpu: &str| row(serde_json::json!({"traits": {"gpu": gpu}}));
        assert!(!measured("hardware").same_device(&measured("software")));
        let mut image = first.clone();
        image.worker_image = Some("another".into());
        assert!(!first.same_device(&image));
        for changed in [
            serde_json::json!({"id": "b"}),
            serde_json::json!({"name": "Test iPad"}),
            serde_json::json!({"kind": "emulator"}),
            serde_json::json!({"platform": "iPadOS"}),
            serde_json::json!({"model": "iPhone 17"}),
            serde_json::json!({"lab": {"tags": ["qa"], "state": "ready"}}),
        ] {
            assert!(!first.same_device(&row(changed.clone())), "{changed}");
        }
        let mut version = first.clone();
        version.os_version = Some("26.1".into());
        assert!(!first.same_device(&version));
    }
}
