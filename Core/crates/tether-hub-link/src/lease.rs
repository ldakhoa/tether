//! The lease channel: files, ports, commands and adb of one device a client holds through the hub.
//!
//! A client that holds a device asks for a channel on its attach circuit with the request
//! [`TOOL`]. The hub answers it itself, with a [`Grant`] as the text of a `done` reply, and
//! keeps only the key's hash, bound to that grant. The client then opens a WebSocket at
//! [`CHANNEL_PATH`] with the same token and the key in [`KEY_HEADER`]; the hub asks the Mac to
//! dial a circuit for it (`HubMessage::OpenLeaseChannel`) and splices the two byte streams. TLS
//! ends at the hub, which forwards the bytes without reading or keeping them; nothing here
//! encrypts them from end to end.
//!
//! Inside, client and Mac speak yamux ([`mux`]): each stream starts with one length-prefixed
//! JSON [`Head`] from the client, at most [`MAX_HEAD`] bytes, and one [`Answer`] from the Mac with
//! a stable [`Code`] and a sentence. Data follows in chunks ([`data`]) that end with the SHA-256
//! of everything sent, so nothing is taken for complete until it matched. A port rule ([`ports`])
//! is a stream that stays open as long as the rule; the connections it carries are streams of
//! their own, which the Mac opens for a reversed port, and hold raw bytes after their head. An adb
//! service ([`adb`]) is a stream of raw bytes too, for as long as it runs.
//!
//! The Mac keeps everything a channel made under the agent circuit's own scope
//! ([`scope`]): when the hold ends for any reason it ends the streams, deletes the lease's folder
//! and only then releases the device.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub mod activity;
pub mod adb;
pub mod archive;
pub mod commands;
pub mod data;
pub mod markers;
pub mod mux;
pub mod names;
pub mod port_list;
pub mod ports;
pub mod scope;
pub mod screen;
pub mod server;
pub mod store;
#[cfg(test)]
mod tests;
mod turn;

/// The request a client sends on its attach circuit to get a channel key.
pub const TOOL: &str = "lease_channel";
/// The channel's WebSocket path on the hub.
pub const CHANNEL_PATH: &str = "/api/v1/lease/channel";
/// The header that carries the channel key. Never put the key in a URL.
pub const KEY_HEADER: &str = "tether-lease-key";
/// The most streams for files a channel has open at once.
pub const MAX_STREAMS: usize = 128;
/// The most connections all port rules of a hold carry at once. They have their own bound, so
/// that a busy port never keeps a file from moving, and the other way round.
pub const MAX_CONNECTIONS: usize = 64;
/// The most port rules, forwarded and reversed together, one hold has at once.
pub const MAX_RULES: usize = 8;
/// The lowest port on a device a rule can name.
pub const MIN_DEVICE_PORT: u16 = 1024;
/// The most adb services of a hold that run at once, beside its files and connections.
pub const MAX_ADB_SERVICES: usize = 32;
/// The longest name of an adb service, which holds the whole command of a `shell`.
pub const MAX_ADB_SERVICE: usize = 16 * 1024;
/// The largest request or answer that starts a stream.
pub const MAX_HEAD: usize = 64 * 1024;
/// The largest data chunk inside a stream.
pub const MAX_CHUNK: usize = 64 * 1024;
/// A transfer that receives no byte for this long ends.
pub const STALL: Duration = Duration::from_secs(30);
/// While an operation on the device runs, the Mac answers [`Code::Working`] this often, so the
/// client knows it goes on and the hold does not go idle.
pub const WORKING_INTERVAL: Duration = Duration::from_secs(10);
/// The longest a client waits for an operation on the device: a person's approval (two minutes
/// at most) and the longest copy or install. After that its outcome is unknown.
pub const OPERATION_LIMIT: Duration = Duration::from_secs(30 * 60);
/// The largest file or folder one lease keeps.
pub const MAX_ENTRY_BYTES: u64 = 2 * GIB;
/// What all entries of one lease may take together.
pub const MAX_LEASE_BYTES: u64 = 4 * GIB;
/// The most entries one lease keeps.
pub const MAX_ENTRIES: usize = 200;
/// The most files, folders and links one folder entry holds.
pub const MAX_MEMBERS: usize = 20_000;
/// The free space a write leaves on the Mac, unless its owner chose another amount (`--free-disk`).
pub const MIN_FREE_BYTES: u64 = 4 * GIB;
/// How long the Mac waits for a channel's streams to stop when the hold ends, before it deletes
/// the lease's files. The release that follows still fits the five seconds the agent circuit
/// waits to confirm it.
pub const CLEANUP_LIMIT: Duration = Duration::from_secs(3);
/// What all copies of one hold to its device (`push_app` and `add_media`) may take together,
/// however often the same entry is copied. The device's data is on the Mac's volume.
pub const MAX_COPIED_BYTES: u64 = 8 * GIB;
/// The largest `.apk` entry an emulator installs. The whole file is read into memory.
pub const MAX_APK_BYTES: u64 = 512 * 1024 * 1024;
/// How long a stopping Tether waits for its holds to delete their files and release their
/// devices. What is left then is marked, and the next start finishes it.
pub const STOP_LIMIT: Duration = Duration::from_secs(6);
/// What a quarantined device says when its last hold's files could not be deleted. A restart
/// tries again, and frees the device only if that works.
pub const QUARANTINED: &str = "Tether could not delete the files of the last hold on this device. Restart Tether on this Mac to try again; the device comes back once they are deleted.";
/// What a quarantined device says after an operation was cut off, or Tether restarted while one
/// ran: the Mac's own tools may still finish it.
pub const QUARANTINED_UNSURE: &str = "An operation of the last hold may still be running on this device. It comes back after a few minutes, or once the device was shut down.";
/// What a quarantined device says after an operation met its own time limit, so nothing says
/// when it ends.
pub const QUARANTINED_TIMED_OUT: &str = "An operation of the last hold did not end in time and may still be running on this device. Shut the device down to use it again.";
/// What a quarantined device says after a restart of it was cut off, or Tether restarted during
/// one. The device passes through a shutdown of the restart's own, so shutting it down does not
/// help.
pub const QUARANTINED_RESTART: &str = "A restart from the last hold may still be running on this device. It comes back after a few minutes.";
/// What a quarantined device says after a restart met its own time limit.
pub const QUARANTINED_RESTART_TIMED_OUT: &str = "A restart from the last hold did not end in time and may still be running on this device. Start the device if it is off, then shut it down to use it again.";
/// What a quarantined device says while an operation of its last hold still runs. It comes back
/// by itself once the operation ended and its files are deleted.
pub const QUARANTINED_RUNNING: &str = "An operation of the last hold is still running on this device. It comes back when the operation ends.";
/// What a quarantined device says when the last hold's port rules could not be ended.
pub const QUARANTINED_PORTS: &str = "Tether could not make sure that the ports of the last hold on this device are closed. It tries again for a minute; if this stays, shut the device down to use it again.";
/// What a client hears when the hub forwarded [`TOOL`] to the Mac instead of answering it.
pub const OLD_HUB: &str = "This hub cannot open files, ports or adb of a held device. Update the hub to the current Tether version.";
/// What the hub answers when the Mac did not say it offers a lease feature.
pub const OLD_OR_CLOSED_MAC: &str = "The Mac holding this device offers neither files, ports nor adb for it. Its owner can turn them on with --fleet-agent-files, --fleet-agent-ports and --fleet-agent-adb, on a current Tether version. Commands and adb work only in an Android emulator that is deleted when its hold ends: connect with --platform android --capabilities single_use.";
/// What the hub answers for a device of a machine that is not a Mac.
pub const NOT_ON_LINUX: &str = "The Linux machine holding this device offers no files, ports or commands. Use an emulator on a Mac for them. It can offer adb, for emulators without a network, when its owner starts it with --fleet-agent-adb. The other steps inside the device work here too.";
/// What a client hears when it may use the channel, but not for files.
pub const NO_FILES: &str = "This hold does not allow files. The Mac's owner can turn them on with --fleet-agent-files, and the hub's operator can allow them for the pool.";
/// What a client hears when it may use the channel, but not for ports.
pub const NO_PORTS: &str = "This hold does not allow ports. Whoever takes the hold allows them with --allow-ports, the Mac's owner with --fleet-agent-ports, and the hub's operator with the pool's allow list. A Linux machine offers no ports. A pool that lists the allowed ports also needs a Mac on a current Tether version.";

/// What a client hears when it may use the channel, but not for adb.
pub const NO_ADB: &str = "This hold does not allow adb. Only an Android emulator that is deleted when its hold ends and that cannot reach its machine's other devices has it; the machine's owner can turn it on with --fleet-agent-adb, and the hub's operator can allow it for the pool.";

/// What a client hears when it asks for egress on a hold that does not have it.
pub const NO_EGRESS: &str = "This device's traffic cannot be led through your computer. Only an Android emulator that is deleted when its hold ends can do that, on a Mac whose owner turned on --fleet-agent-ports: connect with --platform android --capabilities egress. A Mac or a pool that lists the allowed ports does not offer it. A simulator has no network of its own, it shares the one of its Mac.";

const GIB: u64 = 1024 * 1024 * 1024;

/// What a hold can do beside its tools. Each needs its own yes on the Mac, and a pool can narrow
/// it. All but [`Self::Screen`] go through the lease channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Files,
    Ports,
    Adb,
    /// Commands in an emulator's shell ([`commands`]). Only a disposable worker offers them, whose
    /// emulator is deleted with its one hold, and the person at its Mac answers for that hold.
    Commands,
    /// The live picture and touches of the device, on a circuit of its own ([`screen`]).
    Screen,
    /// Web traffic of an emulator through the client's computer ([`Head::Egress`]). Only a
    /// disposable worker offers it: an emulator that stays has apps of its owner in it, whose
    /// traffic is no client's to see.
    Egress,
    /// Saving the held device as a new version ([`crate::agent::SAVE_BASELINE`]). A pool allows
    /// it like the others, and only by name. It is a request on the hold itself, so no channel
    /// grant ever has it.
    Baselines,
}

impl Feature {
    pub const ALL: [Self; 7] = [
        Self::Files,
        Self::Ports,
        Self::Adb,
        Self::Commands,
        Self::Screen,
        Self::Egress,
        Self::Baselines,
    ];

    /// The name in a pool's `allow` list and in a channel grant.
    pub fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Ports => "ports",
            Self::Adb => "adb",
            Self::Commands => "commands",
            Self::Screen => "screen",
            Self::Egress => "egress",
            Self::Baselines => "baselines",
        }
    }

    /// Whether only an Android device has it.
    pub fn is_android_only(self) -> bool {
        matches!(self, Self::Adb | Self::Commands | Self::Egress)
    }

    /// Whether a lease channel carries it.
    pub fn is_in_channel(self) -> bool {
        self != Self::Screen
    }

    /// The feature the Mac lists in its hello when its owner turned this on.
    pub fn hello(self) -> &'static str {
        match self {
            Self::Files => crate::protocol::FEATURE_LEASE_FILES,
            Self::Ports => crate::protocol::FEATURE_LEASE_PORTS,
            Self::Adb => crate::protocol::FEATURE_LEASE_ADB,
            Self::Commands => crate::protocol::FEATURE_LEASE_COMMANDS,
            Self::Screen => crate::protocol::FEATURE_LEASE_SCREEN,
            Self::Egress => crate::protocol::FEATURE_LEASE_EGRESS,
            Self::Baselines => crate::protocol::FEATURE_SAVE_BASELINE,
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|feature| feature.name() == name)
    }
}

/// A stable answer code. A client matches the code, never the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Ok,
    /// The Mac waits for the data of a `put`.
    Ready,
    /// The operation on the device goes on; its answer follows.
    Working,
    InvalidRequest,
    InvalidName,
    NotFound,
    Exists,
    Busy,
    TooLarge,
    LeaseFull,
    TooManyEntries,
    TooManyMembers,
    VolumeFull,
    Stalled,
    ChecksumMismatch,
    BadArchive,
    NotAllowed,
    Unsupported,
    NeedsApproval,
    Declined,
    DeviceFailed,
    /// The app has no file at the path a pull named.
    NoAppFile,
    /// A file is needed and the entry or the app's path is a folder.
    NotAFile,
    /// A folder is needed and the entry, or one on the way to the app's path, is a file.
    NotAFolder,
    /// The app is not installed on the device.
    UnknownApp,
    /// The device takes less than the file holds (an Android emulator: 64 MiB for a file, more
    /// for an app).
    DeviceLimit,
    /// Photos cannot import media in a sandboxed simulator.
    SandboxMedia,
    /// The hold copied as much to the device as one hold may.
    CopyLimit,
    /// Something else has the port a reverse asked for.
    PortInUse,
    /// The port belongs to the adb daemon of the emulator.
    AdbPort,
    /// The hold has this rule already.
    RuleExists,
    /// The hold has as many rules as one hold may.
    TooManyRules,
    /// No open rule names this port.
    NoRule,
    /// The Mac's owner or the Mac's pool lists the ports agents may use, and this is not one.
    PortNotAllowed,
    /// No app or service of the device listens on the port.
    NothingListening,
    /// The device ended the rule by itself.
    RuleEnded,
    /// A command without its words: a terminal for a person.
    NoTerminal,
    /// The input of a command is larger than one takes.
    InputTooLarge,
    /// The command met its time limit and was ended in the guest.
    CommandTimedOut,
    /// The emulator ended the connection before it said how the command ended.
    CommandLost,
    /// The emulator stays after the hold, and nothing can list what a command changes in it.
    OnlyDisposable,
    /// The Mac has less free disk space than its owner keeps.
    InsufficientDisk,
    /// The command was cut off, and the guest did not confirm that it ended.
    CommandUnsure,
    /// Someone set a proxy in the emulator, which egress would replace.
    ProxyInUse,
    /// The emulator did not confirm that the proxy of egress is gone.
    ProxyLeft,
    /// Tether does not pass this adb service on.
    AdbService,
    Ended,
    Internal,
    /// A code of a later version.
    #[serde(other)]
    Unknown,
}

impl Code {
    /// The sentence the Mac sends with the code. Fixed, so that no path, name or provider output
    /// leaves the Mac in it.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Ok => "Done.",
            Self::Ready => "Send the data.",
            Self::Working => "The Mac is still working on this.",
            Self::InvalidRequest => "Check the request and its fields.",
            Self::InvalidName => {
                "Use a name of 1 to 128 letters, digits, spaces and . _ + @ - that does not start with . or -."
            }
            Self::NotFound => "No such entry in this lease's files.",
            Self::Exists => "An entry has this name. Ask to replace it.",
            Self::Busy => "Another transfer uses this entry. Try again when it ends.",
            Self::TooLarge => "An entry can hold at most 2 GiB.",
            Self::LeaseFull => "This lease's files can hold at most 4 GiB. Delete an entry first.",
            Self::TooManyEntries => "This lease keeps at most 200 entries. Delete one first.",
            Self::TooManyMembers => "A folder can hold at most 20,000 files, folders and links.",
            Self::VolumeFull => {
                "The Mac needs its free space to start devices. Ask its owner to free space."
            }
            Self::Stalled => "No data arrived for 30 seconds. Send it again.",
            Self::ChecksumMismatch => "The data did not match its checksum. Send it again.",
            Self::BadArchive => {
                "The folder holds something Tether does not unpack: only files, folders and links that stay inside."
            }
            Self::NotAllowed => "This lease does not allow that. Ask the hub's operator.",
            Self::Unsupported => "This device cannot do that. Use a simulator or emulator.",
            Self::NeedsApproval => {
                "Nobody at the Mac could approve this. Its owner can allow it with --allow."
            }
            Self::Declined => "The Mac declined this or the hold ended.",
            Self::DeviceFailed => {
                "The device could not do this. Check the app, the path and the device."
            }
            Self::NoAppFile => "The app has no file at that path.",
            Self::NotAFile => "This needs a file, and what you named is a folder.",
            Self::NotAFolder => {
                "This needs a folder, and what you named is or goes through a file."
            }
            Self::UnknownApp => "The app is not installed on the device. Install it first.",
            Self::SandboxMedia => "Media import is unavailable in the simulator sandbox.",
            Self::DeviceLimit => {
                "Tether copies files of at most 64 MiB to or from an Android emulator, and installs apps of at most 512 MiB."
            }
            Self::CopyLimit => {
                "One hold copies at most 8 GiB to its device. Release the device and take it again."
            }
            Self::PortInUse => {
                "Something else uses this port for the device. Choose another port, or end what uses it."
            }
            Self::AdbPort => {
                "This port belongs to the emulator's adb, which port rules do not open. Choose the port of an app or service."
            }
            Self::RuleExists => "This hold has a rule for this port already. End it first.",
            Self::TooManyRules => "One hold has at most 8 port rules. End one first.",
            Self::NoRule => "This hold has no open rule for this port.",
            Self::PortNotAllowed => "Port rules may not use this port here. Choose an allowed one.",
            Self::NothingListening => {
                "Nothing on the device listens on this port. Start the app or service that does."
            }
            Self::RuleEnded => {
                "The device ended this rule, as when it restarts. Ask for the rule again."
            }
            Self::NoTerminal => commands::NO_TERMINAL,
            Self::InputTooLarge => "A command reads at most 8 MiB as its input.",
            Self::CommandTimedOut => "The command met its time limit and was ended.",
            Self::CommandLost => {
                "The emulator did not say how the command ended, as when it restarts. Check the device before you run it again."
            }
            Self::OnlyDisposable => commands::ONLY_DISPOSABLE,
            Self::InsufficientDisk => crate::agent::INSUFFICIENT_DISK,
            Self::CommandUnsure => {
                "The command was cut off, but the emulator did not confirm that it ended. It may run until the hold ends."
            }
            Self::ProxyInUse => {
                "The emulator has a proxy set already, which this would replace. Take it away first."
            }
            Self::ProxyLeft => {
                "The emulator did not confirm that its proxy setting is gone, and the proxy no longer answers. Turn egress on and off again, or release the device."
            }
            Self::AdbService => {
                "Tether does not pass this adb command on. Shells, installs, copies, logs, debuggers and the device's own sockets work; restarting or reconfiguring the device's adb does not."
            }
            Self::Ended => "The hold ended.",
            Self::Internal => "The Mac could not do this. Try again.",
            Self::Unknown => "The Mac answered with a code this client does not know.",
        }
    }
}

/// A file or a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Folder,
}

/// The request that starts a stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Head {
    /// Store `size` bytes under `name`: a file's bytes, or a folder as a tar stream.
    Put {
        name: String,
        kind: EntryKind,
        size: u64,
        #[serde(default)]
        replace: bool,
    },
    /// Send an entry: a file's bytes from `offset`, at most `length` of them, or a folder as a tar
    /// stream.
    Get {
        name: String,
        #[serde(default)]
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<u64>,
    },
    List {},
    Delete {
        name: String,
    },
    /// Copy file entry `name` to `path` inside app `app`'s data folder on the device.
    PushApp {
        name: String,
        app: String,
        path: String,
    },
    /// Copy the file at `path` inside app `app`'s data folder to entry `name`.
    PullApp {
        app: String,
        path: String,
        name: String,
        #[serde(default)]
        replace: bool,
    },
    /// Add a photo or video entry to the device's library.
    AddMedia {
        name: String,
    },
    /// Install an `.app` folder or `.apk` entry, with the Mac's approval.
    Install {
        name: String,
    },
    /// Hand what the device's apps send to `localhost:port` to the client, each connection as a
    /// stream the Mac opens with an [`Arrival`]. The rule lasts as long as this stream: a client
    /// that ends its side is answered once the rule is gone.
    Reverse {
        port: u16,
    },
    /// [`Head::Reverse`] of `port`, with the emulator's system proxy set to it for as long as the
    /// rule lasts. What arrives there speaks HTTP to a proxy, which the client is.
    Egress {
        port: u16,
    },
    /// Let the client connect to `localhost:port` on the device. Lasts like [`Head::Reverse`].
    Forward {
        port: u16,
    },
    /// One connection through an open [`Head::Forward`] rule. Raw bytes follow the answer.
    Connect {
        port: u16,
    },
    /// Run `words`, a program and its arguments, in the shell of an emulator for at most
    /// `seconds`, with `input` bytes to read ([`commands`]).
    Run {
        words: Vec<String>,
        #[serde(default)]
        input: u64,
        seconds: u32,
    },
    /// Open a service of the emulator's adb daemon ([`adb::Service`]). Raw bytes follow the
    /// answer until either side ends.
    Adb {
        service: String,
    },
    /// Ask what the adb daemon says about its device, answered in [`Answer::adb`].
    AdbDevice {},
}

impl Head {
    /// What a channel must allow for this request.
    pub fn feature(&self) -> Feature {
        match self {
            Self::Put { .. }
            | Self::Get { .. }
            | Self::List {}
            | Self::Delete { .. }
            | Self::PushApp { .. }
            | Self::PullApp { .. }
            | Self::AddMedia { .. }
            | Self::Install { .. } => Feature::Files,
            Self::Reverse { .. } | Self::Forward { .. } | Self::Connect { .. } => Feature::Ports,
            Self::Run { .. } => Feature::Commands,
            Self::Egress { .. } => Feature::Egress,
            Self::Adb { .. } | Self::AdbDevice {} => Feature::Adb,
        }
    }
}

/// What starts a stream the Mac opens: a connection an app of the device made to a reversed
/// port. Raw bytes follow it both ways, without an answer; a client that cannot take the
/// connection drops the stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arrival {
    /// The port on the device.
    pub port: u16,
}

/// One entry of a lease's files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
}

/// What an adb client is told about the held emulator.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdbAbout {
    #[serde(default)]
    pub product: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub device: String,
    /// The features of the daemon an adb client may use through Tether.
    #[serde(default)]
    pub features: Vec<String>,
}

/// The answer that follows a [`Head`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub code: Code,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<EntryKind>,
    /// The bytes that follow (a file's range), or an entry's size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<Entry>>,
    /// What all entries take together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adb: Option<AdbAbout>,
}

impl Answer {
    pub fn code(code: Code) -> Self {
        Self {
            code,
            message: code.sentence().into(),
            kind: None,
            size: None,
            entries: None,
            used: None,
            adb: None,
        }
    }
}

impl From<Code> for Answer {
    fn from(code: Code) -> Self {
        Self::code(code)
    }
}

/// What a device does for a lease's files. Each runs on the held device, under the hold and the
/// Mac's approval rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceOperation {
    /// Copy the file at `source` (in the lease's folder) to `path` in app `app`'s data folder.
    PushAppFile {
        app: String,
        path: String,
        source: std::path::PathBuf,
    },
    /// Copy the file at `path` in app `app`'s data folder to `destination`, which does not exist
    /// yet, in the lease's folder. A file larger than `limit` bytes is not copied, or not past
    /// `limit`, and answers [`Code::TooLarge`].
    PullAppFile {
        app: String,
        path: String,
        /// The entry's name, which the Mac's question shows.
        name: String,
        destination: std::path::PathBuf,
        limit: u64,
    },
    /// Add the photo or video at `file` to the device's library.
    AddMedia { file: std::path::PathBuf },
    /// Install the `.app` folder or `.apk` at `bundle`.
    Install { bundle: std::path::PathBuf },
}

impl DeviceOperation {
    /// The most any operation takes on the device.
    pub const LONGEST_LIMIT: Duration = Duration::from_secs(5 * 60);

    /// The most this operation takes on the device, once approved: the limit the Mac's own tools
    /// have for it.
    pub fn limit(&self) -> Duration {
        match self {
            Self::Install { .. } => Self::LONGEST_LIMIT,
            Self::PushAppFile { .. } | Self::PullAppFile { .. } | Self::AddMedia { .. } => {
                Duration::from_secs(3 * 60)
            }
        }
    }
}

/// The grant the hub gives a client for its channel. Its `Debug` leaves the key out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub key: String,
    /// What the channel may do. A feature this build does not know, from a newer hub, is left
    /// out rather than refusing the grant.
    #[serde(deserialize_with = "known_features")]
    pub allow: Vec<Feature>,
    /// The host and pool permit the private Metro port. Never infer it from ports alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub metro: bool,
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant")
            .field("allow", &self.allow)
            .finish_non_exhaustive()
    }
}

pub(crate) fn known_features<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Feature>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    Ok(names
        .iter()
        .filter_map(|name| Feature::parse(name))
        .collect())
}
