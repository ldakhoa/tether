//! The holder: a small background process that owns one attachment to a Fleet booking and answers
//! `tether-fleet device` commands over a private socket.
//!
//! It acts only through [`Devices`], the code behind Fleet MCP's device tools, so the allow-list,
//! checks, limits and refusals are the same. It never repeats an action whose outcome is unknown and
//! never connects again: when the connection is lost the hold ends for good.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::model::CallToolResult;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tether_hub_link::agent::{DEVICE_STOPPED, SAVE_BASELINE};
use tether_hub_link::agent_label::AgentLabel;
use tether_hub_link::baseline::{save::reason as save_reason, valid_digest};
use tether_hub_link::creation;
use tether_hub_link::dial::LONGEST_WAIT_SECONDS;
use tether_hub_link::refusal::{Code, Refusal};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;

use super::line::{self, Borrow, Said};
use super::store::{LastAction, Record, Store, now};
use super::wire::{Answer, Call, Image, MAX_ANSWER, MAX_CALL};
use super::{VERSION, exit};
use crate::fleet_mcp::devices::commands::{Command, RUN_IN_GUEST};
use crate::fleet_mcp::devices::{Devices, STAY_LIMIT, guest};
use crate::http_client::HttpClient;
use crate::lease_channel::hosts::AllowHosts;
use crate::problem::Problem;
use crate::spec::FleetDeviceAccess;

pub(super) const CHECK_OUTCOME: &str =
    "Check the same device. Do not repeat an action with an unknown outcome.";
const BUSY: &str = "Another device call is still running.";
const MAX_LOG: u64 = 64 * 1024;
/// Seconds past the lease on this machine's clock before the holder ends the hold itself.
const LIMIT_GRACE: i64 = 3;
/// Commands answered at once; one acts and the rest are refused, so this is only a bound.
const MAX_CONNECTIONS: usize = 16;
/// The longest booking of a hub whose operator changed nothing, for a missing answer.
pub(super) const USUAL_CEILING: u64 = 3600;
/// How often the holder reads the booking to notice an end it was not told about: every 15
/// seconds, or more often for a short lease, so that the reason is known before it runs out.
fn booking_poll(lease_seconds: u64) -> Duration {
    Duration::from_secs((lease_seconds / 10).clamp(1, 15))
}

/// Until the next look at the booking: also just when the time runs out, because someone may have
/// renewed the booking elsewhere.
fn next_check(lease_seconds: u64, left: i64) -> Duration {
    booking_poll(lease_seconds).min(Duration::from_secs(left.max(1) as u64))
}

/// What `connect` hands its holder on standard input. It holds no token.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Config {
    pub name: String,
    pub origin: String,
    /// Empty while the hub chooses the device: then it is the one the booking gets.
    pub session_id: String,
    pub revision: String,
    /// None for a lab phone of a hub that books virtual devices only: it is claimed directly.
    pub booking_id: Option<String>,
    /// What the device must be, for the hub to choose it: the `match` of the booking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criteria: Option<Value>,
    /// The group or channel features of a pinned device can change without a new revision.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub pinned_filters: Map<String, Value>,
    /// The booking's top-level `require` when the command chose one session and revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_require: Option<String>,
    /// The `serviceTier` of the booking. The device is started in it once it is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<Value>,
    /// How the booking shows in lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether the booking asks for retention `none`.
    #[serde(default)]
    pub keeps_nothing: bool,
    /// The caller's pairs about the booking.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, String>,
    /// Whether a lab's real phone or tablet is meant.
    #[serde(default)]
    pub physical: bool,
    pub existing_booking: bool,
    pub run_id: Option<String>,
    /// The name the caller's agent gave itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_label: Option<String>,
    /// Sent once, with the claim, and kept nowhere else.
    #[serde(default)]
    pub metadata: serde_json::Map<String, Value>,
    /// None leaves the length to the hub's `lease-default`. Always set for a lab phone, whose
    /// time only the holder counts.
    pub lease_seconds: Option<u64>,
    /// The length to ask for when `lease_seconds` is None and the hub has no default either.
    pub usual_lease_seconds: u64,
    pub max_lease_seconds: Option<u64>,
    /// None leaves the wait to the hub's `queue-wait`: the hub chooses the device, so no listing
    /// said how long that is.
    pub wait_seconds: Option<u64>,
    pub boot: bool,
    pub keep: bool,
    pub idle_seconds: Option<u64>,
    /// When the Mac releases a hold without an action, where it is not the usual five minutes.
    pub idle_limit_seconds: Option<u64>,
    /// The longest one start may take on the Mac, where it is not the usual time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<u64>,
    /// The process to follow, with its start time so that a reused number does not count.
    pub bind_pid: Option<(u32, u64)>,
    pub permissions: Permissions,
    /// The typing choice made at connect; `auto` is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typing: Option<String>,
    /// `--install-url` and its `--sha256`. The address may hold a secret, so it is handed over
    /// here and kept nowhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_sha256: Option<String>,
    pub device: Option<String>,
    pub platform: Option<String>,
    pub host: Option<String>,
    /// What the machine runs, when it is not a Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_system: Option<String>,
    /// Set by `borrow`, which waits in line and tells what goes on meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub borrow: Option<Borrow>,
}

impl Config {
    /// `sentence`, written about a Mac, for the machine that has the device.
    fn says(&self, sentence: String) -> String {
        match self.host_system {
            None => sentence,
            Some(_) => tether_hub_link::system::about_a_machine(&sentence),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Permissions {
    /// The folder `device files` reads and writes, resolved.
    pub files: Option<std::path::PathBuf>,
    pub ports: bool,
    /// The hosts beyond this machine `device reverse` may lead to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<AllowHosts>,
    /// Whether `device egress` may lead an emulator's web traffic through this machine.
    #[serde(default)]
    pub egress: bool,
    #[serde(default)]
    pub device_changes: bool,
    #[serde(default)]
    pub logs: bool,
    #[serde(default)]
    pub guest_commands: bool,
    #[serde(default)]
    pub save_baseline: bool,
    /// Whether `device adb` may open an adb server on this machine.
    #[serde(default)]
    pub adb: bool,
    pub screenshots: bool,
    pub installs: bool,
    #[serde(default)]
    pub private_downloads: bool,
    pub clear_state: bool,
    pub recordings: bool,
    pub share_live: bool,
    #[serde(default)]
    pub watch_private: bool,
    pub live_grid: bool,
    pub share_verified_flows: bool,
}

impl Permissions {
    pub fn names(&self) -> Vec<String> {
        [
            (self.screenshots, "allow-screenshots"),
            (self.installs, "allow-installs"),
            (self.private_downloads, "allow-private-downloads"),
            (self.clear_state, "allow-clear-state"),
            (self.recordings, "allow-recordings"),
            (self.files.is_some(), "allow-files"),
            (self.ports, "allow-ports"),
            (self.hosts.is_some(), "allow-hosts"),
            (self.egress, "allow-egress"),
            (self.device_changes, "allow-device-changes"),
            (self.logs, "allow-logs"),
            (self.guest_commands, "allow-guest-commands"),
            (self.save_baseline, "allow-save-baseline"),
            (self.adb, "allow-adb"),
            (self.share_live, "share-live"),
            (self.watch_private, "watch-private"),
            (self.live_grid, "live-grid"),
            (self.share_verified_flows, "share-verified-flows"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_owned())
        .collect()
    }

    fn access(&self, physical: bool) -> FleetDeviceAccess {
        FleetDeviceAccess {
            files: self.files.clone(),
            ports: self.ports,
            hosts: self.hosts.clone(),
            egress: self.egress,
            device_changes: self.device_changes,
            logs: self.logs,
            guest_commands: self.guest_commands,
            save_baseline: self.save_baseline,
            adb: self.adb,
            physical,
            recordings: self.recordings,
            // The command reads a flow file itself and sends its text.
            flow_files: false,
            save_flows: false,
            clear_state: self.clear_state,
            installs: self.installs,
            private_downloads: self.private_downloads,
            share_live: self.share_live || self.watch_private,
            watch_private: self.watch_private,
            live_grid: self.live_grid,
            share_verified_flows: self.share_verified_flows,
        }
    }
}

/// When a process started, so that a reused process number is not mistaken for it.
pub(super) fn process_start(pid: u32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        tether_core::statefile::process_start_time(pid as i32)
    }
    #[cfg(not(target_os = "macos"))]
    {
        stat_start(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }
}

/// Field 22 of Linux's `/proc/PID/stat`, counted after the command name in parentheses. A process
/// that exited but was not collected by its parent, as happens in containers, has no start time.
#[cfg(any(test, not(target_os = "macos")))]
fn stat_start(stat: &str) -> Option<u64> {
    let fields = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    if matches!(fields.first(), Some(&("Z" | "X" | "x"))) {
        return None;
    }
    fields.get(19)?.parse().ok()
}

pub(super) fn process_alive(pid: u32, started: u64) -> bool {
    let Some(raw) = rustix::process::Pid::from_raw(pid as i32) else {
        return false;
    };
    let exists = match rustix::process::test_kill_process(raw) {
        Ok(()) => true,
        Err(error) => error == rustix::io::Errno::PERM,
    };
    exists && process_start(pid) == Some(started)
}

// The log holds typed event names only: no IDs, paths, screen text, typed text or tokens.
static LOGGED: AtomicU64 = AtomicU64::new(0);

pub(super) fn log(event: &str) {
    let line = format!("{} {event}\n", now());
    let total = LOGGED.fetch_add(line.len() as u64, Ordering::Relaxed) + line.len() as u64;
    if total <= MAX_LOG {
        let _ = std::io::stderr().write_all(line.as_bytes());
    } else if total - (line.len() as u64) <= MAX_LOG {
        let _ = std::io::stderr().write_all(b"log limit reached\n");
    }
}

/// The one line `connect` waits for, then standard output goes to /dev/null so that a closed
/// terminal cannot stop the holder. `borrow` also reads what comes before it.
pub(super) struct Ready {
    sent: bool,
}

impl Ready {
    /// A line about the wait. Nobody has to read it.
    pub(super) fn tell(&mut self, value: &Value) {
        if !self.sent {
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{value}").and_then(|()| out.flush());
        }
    }

    fn send(&mut self, value: &Value) -> bool {
        if self.sent {
            return true;
        }
        self.sent = true;
        let mut line = value.to_string();
        line.push('\n');
        let delivered = std::io::stdout().write_all(line.as_bytes()).is_ok()
            && std::io::stdout().flush().is_ok();
        if let Ok(null) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
            // SAFETY: both descriptors are open; dup2 replaces standard output atomically.
            unsafe { libc::dup2(null.as_raw_fd(), 1) };
        }
        delivered
    }

    fn fail(&mut self, problem: impl Into<Problem>) {
        self.send(&json!({"ok":false,"problem":problem.into().json()}));
    }
}

pub(super) fn main(token: Option<String>) -> i32 {
    let mut input = String::new();
    let mut ready = Ready { sent: false };
    if std::io::stdin()
        .take(64 * 1024)
        .read_to_string(&mut input)
        .is_err()
    {
        return exit::USAGE;
    }
    let Some(config) = serde_json::from_str::<Config>(&input)
        .ok()
        .filter(|config| super::store::valid_name(&config.name))
    else {
        ready.fail("The holder was started without a valid request.");
        return exit::USAGE;
    };
    let parent = rustix::process::getppid();
    // Leave the terminal's session so that closing it or pressing Control-C there does not end
    // the hold. SIGTERM still disconnects first.
    let _ = rustix::process::setsid();
    let Some(token) = token.filter(|token| !token.trim().is_empty()) else {
        ready.fail("Set TETHER_HUB_API_TOKEN to a device control token.");
        return exit::USAGE;
    };
    let store = match Store::open() {
        Ok(store) => store,
        Err(message) => {
            ready.fail(message);
            return exit::USAGE;
        }
    };
    let lock = match store.lock(&config.name) {
        Ok(lock) => lock,
        Err(message) => {
            ready.fail(message);
            return exit::USAGE;
        }
    };
    if let Ok(file) = store.open_log(&config.name) {
        // SAFETY: both descriptors are open; dup2 replaces standard error atomically.
        unsafe { libc::dup2(file.as_raw_fd(), 2) };
    }
    let socket = match store.socket(&config.name) {
        Ok(path) => path,
        Err(message) => {
            ready.fail(message);
            return exit::USAGE;
        }
    };
    // This process holds the lock, so a socket file left here belongs to a holder that is gone.
    let _ = std::fs::remove_file(&socket);
    let listener = match std::os::unix::net::UnixListener::bind(&socket) {
        Ok(listener) => listener,
        Err(_) => {
            ready.fail("Cannot open the device session's socket.");
            return exit::USAGE;
        }
    };
    use std::os::unix::fs::PermissionsExt;
    let private = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    if private.is_err() || listener.set_nonblocking(true).is_err() {
        let _ = std::fs::remove_file(&socket);
        ready.fail("Cannot make the device session's socket private.");
        return exit::USAGE;
    }
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        ready.fail("Cannot start the holder.");
        return exit::USAGE;
    };
    let code = runtime.block_on(hold(config, token, store, listener, ready, parent));
    runtime.shutdown_timeout(Duration::from_secs(1));
    // The name stays locked until its socket is gone, so that the next holder's socket is never
    // removed by this one.
    let _ = std::fs::remove_file(&socket);
    drop(lock);
    code
}

/// A booking request for the hub thread.
type Job = Box<dyn FnOnce(&HttpClient) + Send>;

/// Booking requests run on their own thread: the HTTP client has a runtime of its own.
pub(super) struct Hub {
    jobs: std::sync::mpsc::Sender<Job>,
}

impl Hub {
    fn start(origin: &str, token: &str, physical: bool, agent: AgentLabel) -> Result<Self, String> {
        let mut client = HttpClient::hub(origin, "--hub", Some(token))?.with_agent_label(agent);
        if physical {
            client = client.with_real_devices();
        }
        let (jobs, inbox) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for job in inbox {
                job(&client);
            }
        });
        Ok(Self { jobs })
    }

    pub(super) async fn booking(
        &self,
        action: &'static str,
        id: &str,
        selection: Value,
    ) -> Result<Value, Problem> {
        let id = id.to_owned();
        self.ask(move |client| crate::library::booking(client, action, &id, selection))
            .await
    }

    /// Whether the hub offers a lab phone to the next caller, so nobody holds it any more. While
    /// someone does, or while the Mac cleans it, the listing marks it busy.
    async fn phone_is_free(&self, session: &str) -> Result<bool, Problem> {
        let session = session.to_owned();
        self.ask(move |client| {
            let page = crate::library::list(client, "devices", &Map::new())?;
            Ok(page["items"].as_array().into_iter().flatten().any(|row| {
                row["sessionId"] == session.as_str()
                    && super::client::lab_phone(row)
                    && row["lab"]["state"] == "ready"
                    && row["busy"] != true
            }))
        })
        .await
    }

    async fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&HttpClient) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Problem> {
        let gone = || Problem::new(Code::HoldEnded, "The holder lost its hub client.");
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.jobs
            .send(Box::new(move |client| {
                let _ = reply.send(job(client));
            }))
            .map_err(|_| gone())?;
        answer.await.unwrap_or_else(|_| Err(gone()))
    }
}

/// What an administrator's end of the hold says, from the booking's receipt. None when something
/// else ended it.
fn operator_ended(receipt: &Value) -> Option<String> {
    (receipt["code"] == Code::EndedByOperator.word()).then(|| {
        let reason = (receipt["reason"].as_str())
            .and_then(|text| tether_hub_link::administration::reason(text).ok().flatten());
        tether_hub_link::administration::ended_message(reason.as_deref())
    })
}

/// Why the Mac made no device for the booking, in a sentence. Of the receipt only the reasons this
/// version knows are repeated.
pub(crate) fn not_made(receipt: &Value) -> Option<String> {
    let code = ended_code(receipt);
    if let Some(sentence) = not_installed(receipt, code) {
        return Some(sentence.into());
    }
    if code == Code::CreateTimedOut {
        return Some(code.meaning().into());
    }
    let why = match receipt["creation"]["reason"].as_str() {
        _ if code != Code::CreateFailed => return None,
        Some("not_offered") => {
            "Its operator does not offer that device or service tier, or the system is not installed any more."
        }
        Some("busy") => "It is busy.",
        Some("pool_full") => "Its worker pool is full or being drained.",
        Some("low_disk") => "It is low on disk space.",
        Some("low_memory") => "It is low on memory.",
        Some("create") => "The tools of the simulator or emulator refused.",
        Some("boot") => "The device was made and did not start.",
        Some("disconnected") => "It lost its connection to the hub.",
        Some("mismatch") => "What it made is not what was asked for.",
        _ => "It gave no reason.",
    };
    Some(format!("The Mac could not make the device. {why}"))
}

/// What a caller reads whose wait ended before the system was there.
pub(super) const NOT_INSTALLED_YET: &str =
    "The system was not installed in time. The Mac goes on with it, so ask again later.";

/// Why a booking that let a Mac install its system got no device, and who can do something.
fn not_installed(receipt: &Value, code: Code) -> Option<&'static str> {
    Some(match code {
        Code::QueueExpired if receipt["download"]["state"] == "installing" => NOT_INSTALLED_YET,
        Code::InstallFailed => {
            "The Mac could not install the system. Its owner finds the reason in the log there. The same Mac is not asked again for ten minutes."
        }
        Code::LicenceNotAccepted => {
            "The Android system asks for a license that nobody accepted on the Mac. Its owner has to read and accept it there."
        }
        Code::InstallTimeout => {
            "The system was not installed within the hub's time limit, and the Mac stopped. An administrator can install it with a longer one."
        }
        // Of a booking that waits for no system these two mean something else.
        _ if !receipt["download"].is_object() => return None,
        Code::InsufficientDisk => {
            "The Mac has too little free disk space to install the system. Its owner has to make room."
        }
        Code::ToolsMissing => {
            "The Mac lacks the tools that install the system. Its owner has to set up Xcode, or the Android SDK tools and a JDK."
        }
        _ => return None,
    })
}

/// Why a booking that is not attached any more ended, in a sentence.
pub(crate) fn booking_ended(status: &str) -> String {
    match status {
        "expired" => "The booking expired: it was not admitted or attached in time, or reached its time limit.".into(),
        "busy" => "The device is busy. Pass --wait SECONDS to queue for it.".into(),
        "unavailable" => "The Mac or the device became unavailable.".into(),
        "cancelled" | "cancelling" => "The booking was cancelled.".into(),
        "revoked" => "The hub revoked this token's access.".into(),
        "ended" => crate::fleet_mcp::devices::HUB_ENDED.into(),
        "unconfirmed" => "The Mac did not confirm the hold.".into(),
        "interrupted" => "The hub interrupted the booking.".into(),
        _ => "The booking ended.".into(),
    }
}

/// Why a booking ended without the device, in a sentence. When the device itself was free, it
/// names the limit that stood in the way.
fn not_reserved(status: &str, code: Code) -> String {
    match code {
        Code::Requirements => code.meaning().into(),
        Code::Unreported => {
            "A required device trait is unknown. Check the missing information with the hub operator."
                .into()
        }
        _ if status != "busy" => booking_ended(status),
        Code::HostPressure
        | Code::LoadUnknown
        | Code::AgentDrain
        | Code::IosLimit
        | Code::AndroidLimit
        | Code::RunningLimit
        | Code::AgentLimit
        | Code::MemoryBudget
        | Code::LowMemory
        | Code::HostFull
        | Code::AccountFull => format!(
            "{} Pass --wait SECONDS to queue for the device.",
            code.meaning()
        ),
        // Waiting is what the queue has no room for.
        Code::QueueFull | Code::AccountQueueFull => format!("{} Try again later.", code.meaning()),
        _ => booking_ended(status),
    }
}

/// The code of a booking that ended without the device: what its receipt names, or what its
/// status says on a hub that names nothing.
pub(crate) fn ended_code(receipt: &Value) -> Code {
    if let Some(code) = receipt["code"].as_str().and_then(Code::parse) {
        return code;
    }
    match receipt["status"].as_str() {
        Some("expired") => Code::QueueExpired,
        Some("busy") => Code::DeviceBusy,
        Some("unavailable") => Code::HostOffline,
        Some("cancelled" | "cancelling") => Code::Cancelled,
        Some("revoked") => Code::TokenRevoked,
        Some("interrupted") => Code::Interrupted,
        _ => Code::HoldEnded,
    }
}

/// Why the hub ended a held booking. The hub does not say that the Mac's idle limit ended it, so
/// a hold without an action for that long is explained here.
fn hold_ended(status: &str, since_action: Duration, idle: Duration) -> String {
    if status == "ended" && since_action >= idle {
        let seconds = idle.as_secs();
        let time = match (seconds / 60, seconds % 60) {
            (1, 0) => "1 minute".to_owned(),
            (minutes, 0) => format!("{minutes} minutes"),
            (0, 1) => "1 second".to_owned(),
            _ => format!("{seconds} seconds"),
        };
        return format!("No action came for {time}, so the Mac released the device.");
    }
    booking_ended(status)
}

/// The idle limit of the Mac that serves the device: the one its listing gave, else the usual.
fn idle_limit(config: &Config) -> Duration {
    config
        .idle_limit_seconds
        .map_or(tether_hub_link::agent::IDLE, Duration::from_secs)
}

fn hub_refusal(problem: &Problem) -> Option<&'static str> {
    match problem.status? {
        401 | 403 => Some("The hub refused the token: it may have been revoked or expired."),
        404 => Some("The hub no longer knows this booking: it may have restarted."),
        _ => None,
    }
}

struct Holder {
    config: Config,
    devices: Devices,
    hub: Hub,
    store: Store,
    record: Mutex<Record>,
    /// Cancels a running device call when the hold ends.
    cancel: CancellationToken,
    ended: CancellationToken,
    reason: Mutex<Option<String>>,
    ending: AtomicBool,
    /// When the last action finished, or when the hold began. `--idle` counts from here.
    last_command: Mutex<Instant>,
    /// Taken by the one action that runs; a second is refused without reaching the device.
    action: tokio::sync::Mutex<()>,
    /// Set by `device disconnect` when it stops a running action.
    disconnecting: AtomicBool,
    /// Whether what holds `action` is only [`Holder::stay`], over in a moment.
    staying: AtomicBool,
    /// Set while the device is being saved. The hold ends with that, and the command that asked
    /// waits for the outcome, so the end of the booking does not end this session.
    saving: AtomicBool,
    /// Set by the first `device disconnect`; a second one has nothing to stop.
    releasing: AtomicBool,
    /// The lease on this machine's monotonic clock: when the device was attached, and the total
    /// seconds the hub granted from then. The hub's `expiresAt` is on the hub's clock.
    lease: Mutex<(Instant, u64)>,
    /// The seconds first granted: how often to look at the booking, and what `--keep` adds.
    step: u64,
}

impl Holder {
    fn end(&self, reason: impl Into<String>) {
        let mut slot = self.reason.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(reason.into());
        }
        self.ended.cancel();
    }

    /// The answer of a command that came while the hold ends, with why it does.
    fn ending_sentence(&self) -> String {
        match &*self.reason.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(reason) => format!("This device session is ending: {reason}"),
            None => "This device session is ending.".into(),
        }
    }

    /// What the hub says about the end of this hold, if its booking has ended.
    async fn why_ended(&self) -> Option<String> {
        let id = self.config.booking_id.as_ref()?;
        let receipt = self.hub.booking("status", id, Value::Null).await.ok()?;
        let status = (receipt["status"].as_str()).filter(|status| *status != "attached")?;
        Some(operator_ended(&receipt).unwrap_or_else(|| self.config.says(booking_ended(status))))
    }

    fn update(&self, change: impl FnOnce(&mut Record)) {
        let mut record = self.record.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut record);
        if self.store.write(&record).is_err() {
            log("record write failed");
        }
    }

    fn arguments(&self, mut arguments: Map<String, Value>) -> Map<String, Value> {
        arguments.insert("sessionId".into(), json!(self.config.session_id));
        arguments
    }

    /// Whether the device is still held. Only called while holding `action`, so no other device
    /// call can be running and this never waits for one.
    async fn connected(&self) -> bool {
        self.devices.connected().await
    }

    /// `device disconnect`: stops a running action first (its command learns that the outcome is
    /// unknown), then releases the device and ends the hold.
    async fn disconnect(&self) -> Answer {
        if self.releasing.swap(true, Ordering::SeqCst) {
            return self.already_ending();
        }
        let mut stopped = false;
        let guard = match self.action.try_lock() {
            Ok(guard) => Some(guard),
            Err(_) => {
                stopped = true;
                self.disconnecting.store(true, Ordering::SeqCst);
                self.cancel.cancel();
                timeout(Duration::from_secs(20), self.action.lock())
                    .await
                    .ok()
            }
        };
        let mut released = false;
        if guard.is_some() && self.connected().await {
            let result = self
                .devices
                .call(
                    "disconnect_device",
                    self.arguments(Map::new()),
                    &CancellationToken::new(),
                )
                .await;
            released = result.is_ok_and(|result| !content(&result).1) && !self.connected().await;
        } else if guard.is_some() {
            // A stopped action took the connection with it; closing it released the device.
            released = true;
        }
        self.end("Disconnected.");
        drop(guard);
        let name = &self.config.name;
        let text = match (released, stopped) {
            (true, false) => format!("Released {name}."),
            (true, true) => format!(
                "Stopped the running action and released {name}. That action's outcome is unknown."
            ),
            (false, _) => format!(
                "Ending {name}. The release was not confirmed; the Mac releases the device when the connection closes."
            ),
        };
        if released {
            Answer::done(text)
        } else {
            Answer::failed("unknown", &Problem::new(Code::OutcomeUnknown, text))
        }
    }

    /// The caller only waits for the name to be free.
    fn already_ending(&self) -> Answer {
        Answer::done(format!("{} is already ending.", self.config.name))
    }

    /// Runs one command in the held emulator and passes on to `stream` what it prints. The
    /// `device shell` that asked sends nothing more, so when its side closes it is gone, and the
    /// command ends with it.
    async fn shell(
        &self,
        command: Command,
        stream: &mut tokio::net::UnixStream,
    ) -> Result<u8, CallToolResult> {
        let (printed, output) = tokio::sync::mpsc::channel(4);
        let (result, whole) = {
            let (mut asked, mut writer) = stream.split();
            // A `device shell` that was paused takes nothing, and must not keep a hold that ends.
            let late = async {
                self.cancel.cancelled().await;
                sleep(Duration::from_secs(2)).await;
            };
            let forward = async {
                // Dropped at the end of this, which tells the command that nobody reads any more.
                let mut output = output;
                let copy = async {
                    loop {
                        tokio::select! {
                            event = output.recv() => match event {
                                Some(event) => {
                                    if super::wire::print(&mut writer, &event).await.is_err() {
                                        return false;
                                    }
                                }
                                None => return true,
                            },
                            _ = asked.read_u8() => return false,
                        }
                    }
                };
                tokio::select! {
                    whole = copy => whole,
                    () = late => false,
                }
            };
            tokio::join!(
                self.devices
                    .command(&self.config.session_id, command, printed, &self.cancel),
                forward
            )
        };
        if !whole {
            // An answer written into the middle of a piece would be read as output.
            let _ = stream.shutdown().await;
        }
        result
    }

    /// How the save of the device as `name` ends: the booking's receipt says it, long after the
    /// hold. A save that began goes on whatever happens here.
    async fn saved(&self, name: &str, wait: Duration) -> Answer {
        let open = |why: &str| {
            let look = (self.config.booking_id.as_deref())
                .map(|id| {
                    format!(" Check the baseline field with tether-fleet bookings status {id}.")
                })
                .unwrap_or_default();
            unknown(format!(
                "{why} The outcome of saving {name} is unknown. The hold has ended.{look} Do not repeat the save."
            ))
        };
        let Some(id) = &self.config.booking_id else {
            return open("There is no booking to ask.");
        };
        let until = Instant::now() + wait;
        loop {
            match self.hub.booking("status", id, Value::Null).await {
                Ok(receipt) => {
                    let save = &receipt["baseline"];
                    if !save.is_null() && save["asked"].as_str() != Some(name) {
                        return open("The receipt does not name the requested baseline.");
                    }
                    match save["state"].as_str() {
                        Some("saved") => {
                            let Some(digest) =
                                save["digest"].as_str().filter(|value| valid_digest(value))
                            else {
                                return open("The receipt has no complete baseline digest.");
                            };
                            let saved = json!({"baseline":name,"digest":digest});
                            return Answer::done(saved.to_string());
                        }
                        Some("failed") => {
                            let why = save_reason::sentence(save["reason"].as_str());
                            let said = format!(
                                "The hold ended and the save failed. {why} \
                                 Check the booking receipt with tether-fleet bookings status {id}. \
                                 Ask the operator to check {name} in the pool and confirm cleanup of the worker slot."
                            );
                            let problem = Problem::new(Code::BaselineSaveFailed, said);
                            return Answer::failed("failed", &problem);
                        }
                        Some(_) => {}
                        None => return open("The hub knows of no save."),
                    }
                }
                Err(error) => {
                    if let Some(reason) = hub_refusal(&error) {
                        return open(reason);
                    }
                    log("booking check failed");
                }
            }
            if Instant::now() >= until {
                return open("The wait is over (--wait).");
            }
            tokio::select! {
                () = self.cancel.cancelled() => return open("The wait was stopped."),
                () = sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    /// One device action, with the same rules and wording as the MCP tool.
    async fn act(
        &self,
        tool: &str,
        arguments: Map<String, Value>,
        stream: &mut tokio::net::UnixStream,
    ) -> Answer {
        if tool == "disconnect" {
            return self.disconnect().await;
        }
        let phone = self.config.physical;
        let (tool, mut arguments) = if phone {
            on_a_phone(tool, arguments)
        } else {
            (tool, arguments)
        };
        if !self.devices.tools.iter().any(|known| known.name == tool) {
            let sentence = if phone && (guest::is_tool(tool) || tool == RUN_IN_GUEST) {
                tether_hub_link::agent::guest::NOT_ON_A_LAB_PHONE.into()
            } else if phone && crate::fleet_mcp::devices::NOT_ON_PHONES.contains(&tool) {
                "A lab phone is never started, stopped or restarted, and has no simulator keyboard."
                    .into()
            } else {
                missing_permission(tool, &arguments)
            };
            return refused(Code::Usage, sentence);
        }
        let label = label(tool, &arguments);
        let running = match self.action.try_lock() {
            Err(_) if self.staying.load(Ordering::SeqCst) => {
                timeout(STAY_LIMIT, self.action.lock()).await.ok()
            }
            tried => tried.ok(),
        };
        let Some(_running) = running else {
            return refused(
                Code::SessionBusy,
                "Another command is still running. Try again when it finishes, or run device disconnect to stop it.",
            );
        };
        if self.cancel.is_cancelled() {
            return refused(Code::HoldEnded, self.ending_sentence());
        }
        // The version a save makes, and how long to wait for its end, which is for the holder
        // alone.
        let mut version = None;
        if tool == SAVE_BASELINE {
            let wait = arguments.remove("wait").and_then(|wait| wait.as_u64());
            let wait = Duration::from_secs(wait.unwrap_or(crate::defaults::SAVE_SECONDS));
            version =
                (arguments.get("name").and_then(Value::as_str)).map(|name| (name.to_owned(), wait));
            // Before the call: the booking ends while the answer is on its way.
            self.saving.store(true, Ordering::SeqCst);
        }
        // `device status` shows the action while it runs, also after its command was stopped.
        let mut previous = None;
        self.update(|record| {
            previous = record.last_action.replace(LastAction {
                action: label.clone(),
                outcome: "running".into(),
                at: now(),
            });
        });
        // The exit status of `device shell` is the command's own.
        let mut code = exit::OK;
        let result = if tool == RUN_IN_GUEST {
            match shell_command(arguments) {
                Some(command) => Ok(match self.shell(command, stream).await {
                    Ok(status) => {
                        code = status.into();
                        CallToolResult::success(Vec::new())
                    }
                    Err(failed) => failed,
                }),
                None => Err(rmcp::ErrorData::invalid_params(
                    "Check the command's arguments.",
                    None,
                )),
            }
        } else {
            self.devices
                .call(tool, self.arguments(arguments), &self.cancel)
                .await
        };
        // Refused, and the hold goes on.
        if self.saving.load(Ordering::SeqCst) && self.connected().await {
            self.saving.store(false, Ordering::SeqCst);
        }
        if self.disconnecting.load(Ordering::SeqCst) {
            if tool == SAVE_BASELINE {
                return interrupted_save(self.config.booking_id.as_deref());
            }
            return unknown(format!(
                "device disconnect stopped {label} while it ran, so its outcome is unknown. {CHECK_OUTCOME}"
            ));
        }
        let result = match result {
            Err(error) => {
                // Nothing was sent, so the action before this one is still the last.
                self.saving.store(false, Ordering::SeqCst);
                self.update(|record| record.last_action = previous);
                return refused(Code::Usage, translate(&error.message));
            }
            Ok(result) => result,
        };
        let (text, error) = content(&result);
        // A port command found that the hold had ended, before `watch` did. Nothing was done.
        if error
            && tool == "device_ports"
            && reason(&result).and_then(|refusal| refusal.code()) == Some(Code::HoldEnded)
        {
            self.update(|record| record.last_action = previous);
            let answer = match self.why_ended().await {
                Some(why) => {
                    self.end(why.clone());
                    format!("The hold ended, and every port rule with it. {why}")
                }
                None => {
                    let said = text.unwrap_or_default();
                    self.end(said.clone());
                    said
                }
            };
            return refused(Code::HoldEnded, answer);
        }
        if error && text.as_deref() == Some(BUSY) {
            self.update(|record| record.last_action = previous);
            return refused(
                Code::SessionBusy,
                "Another command is still running. Try again when it finishes.",
            );
        }
        if error && text.as_deref() == Some(DEVICE_STOPPED) {
            // The Mac says why, which is more than that the connection is gone.
            self.end(DEVICE_STOPPED);
            return Answer::failed("failed", &Problem::new(Code::DeviceStopped, DEVICE_STOPPED));
        }
        if let Some((name, wait)) = version.filter(|_| self.saving.load(Ordering::SeqCst)) {
            // It began, or its answer was lost and the receipt knows.
            let answer = self.saved(&name, wait).await;
            // After a lost reply even the start of the save can be uncertain.
            // Keep the receipt advice in device status once the holder exits.
            if answer.code == exit::OK {
                self.end(format!("The device was saved as {name}."));
            } else {
                self.end(
                    answer
                        .text
                        .as_deref()
                        .unwrap_or("The save outcome is unknown."),
                );
            }
            return answer;
        }
        if !self.connected().await {
            self.end(format!(
                "The connection to the device ended during {label}. Its outcome is unknown."
            ));
            return unknown(format!(
                "The connection to the device ended during {label}, so its outcome is unknown. The hold has ended. {CHECK_OUTCOME}"
            ));
        }
        if error {
            let message = text.unwrap_or_else(|| "The device action failed.".into());
            if let Some(answer) = channel_refusal(tool, &result, &message) {
                return answer;
            }
            let problem = Problem::of_call(reason(&result), translate(&message));
            let outcome = match problem.code() {
                Some(Code::Declined | Code::NobodyHere) => "declined",
                Some(code) if code.outcome_unknown() => "unknown",
                _ => "failed",
            };
            return Answer::failed(outcome, &problem);
        }
        if tool == "device_adb" {
            // `device env` leads other shells to it.
            let opened = (text.as_deref())
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|answer| serde_json::from_value(answer["adb"].clone()).ok());
            self.update(|record| record.adb = opened);
        }
        Answer {
            outcome: "done".into(),
            code,
            text,
            image: image(&result),
            problem: None,
        }
    }

    /// Tells the Mac that the command this hold is for still runs, so that the Mac does not take
    /// the hold for an idle one. Not while an action runs, which says so itself.
    async fn stay(&self) {
        let Ok(_running) = self.action.try_lock() else {
            return;
        };
        self.staying.store(true, Ordering::SeqCst);
        let stayed = self.devices.stay(&self.config.session_id).await;
        self.staying.store(false, Ordering::SeqCst);
        if let Err(why) = stayed {
            let why = self.why_ended().await.unwrap_or_else(|| why.into());
            self.end(why);
        }
    }

    /// Seconds left of the lease on this machine's clock, and the total granted.
    fn lease_left(&self) -> (i64, u64) {
        let (attached, total) = *self.lease.lock().unwrap_or_else(|e| e.into_inner());
        (total as i64 - attached.elapsed().as_secs() as i64, total)
    }

    fn set_lease(&self, total: u64) {
        let start = {
            let mut lease = self.lease.lock().unwrap_or_else(|e| e.into_inner());
            lease.1 = total;
            lease.0
        };
        let since = start.elapsed().as_secs() as i64;
        self.update(|record| {
            record.lease_seconds = Some(total);
            record.expires_at = Some(now() - since + total as i64);
        });
    }
}

/// An answer without anything sent to the device.
fn refused(code: Code, message: impl Into<String>) -> Answer {
    Answer::failed("refused", &Problem::new(code, message))
}

fn unknown(message: String) -> Answer {
    Answer::failed("unknown", &Problem::new(Code::OutcomeUnknown, message))
}

pub(super) fn interrupted_save(booking: Option<&str>) -> Answer {
    let id = booking.unwrap_or("ID");
    unknown(format!(
        "The outcome of save-baseline is unknown. Do not repeat the save. \
         Check the original booking with tether-fleet bookings status {id}. \
         Confirm the requested version in baseline.asked, a saved state and a complete digest. \
         If uncertain, ask the operator to check the pool and worker slot."
    ))
}

/// The reason a device tool's error names.
fn reason(result: &CallToolResult) -> Option<Refusal> {
    let value = result.structured_content.as_ref()?;
    Some(Refusal::read(0, value.to_string().as_bytes())).filter(|refusal| refusal.named)
}

/// A failed answer of the lease channel. Its words are the channel's own: one that the hub uses
/// too says something else here, so the exit status does not come from the word.
fn channel_refusal(tool: &str, result: &CallToolResult, message: &str) -> Option<Answer> {
    use tether_hub_link::lease::Code;
    if !matches!(
        tool,
        "device_files" | "device_ports" | "device_adb" | RUN_IN_GUEST
    ) {
        return None;
    }
    #[derive(Deserialize)]
    struct Coded {
        code: Code,
        message: String,
    }
    let coded: Coded = serde_json::from_str(message).ok()?;
    let refusal = reason(result)?;
    let (outcome, exit) = match coded.code {
        Code::Declined => ("declined", exit::DECLINED),
        Code::NeedsApproval => ("declined", exit::NOBODY_HERE),
        _ => ("failed", exit::FAILED),
    };
    let text = format!("{} ({})", coded.message, refusal.word());
    let problem = Problem::of_call(Some(refusal), text).with_exit(exit);
    Some(Answer::failed(outcome, &problem))
}

/// The first text block and whether the tool reported an error.
fn content(result: &CallToolResult) -> (Option<String>, bool) {
    let value = serde_json::to_value(result).unwrap_or_default();
    let text = value["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|block| block["type"] == "text")
        .and_then(|block| block["text"].as_str())
        .map(str::to_owned);
    (text, value["isError"] == true)
}

fn image(result: &CallToolResult) -> Option<Image> {
    let value = serde_json::to_value(result).ok()?;
    let block = value["content"]
        .as_array()?
        .iter()
        .find(|block| block["type"] == "image")?;
    Some(Image {
        mime: block["mimeType"].as_str()?.to_owned(),
        data: block["data"].as_str()?.to_owned(),
    })
}

/// The `tether-fleet device` word for an MCP tool.
pub(super) fn command(tool: &str) -> String {
    let word = match tool {
        "query_ui_tree" => "elements",
        "boot_device" => "boot",
        "shutdown_device" => "shutdown",
        "type_text" => "type",
        "press_key" => "key",
        "press_button" => "button",
        "hide_keyboard" => "keyboard hide",
        "toggle_keyboard" => "keyboard toggle",
        "install_app" => "install",
        "uninstall_app" => "uninstall",
        "launch_app" => "launch",
        "terminate_app" => "terminate",
        "open_url" => "open",
        "restart_with_build" => "restart",
        "run_flow" => "flow",
        "start_recording" => "record start",
        "stop_recording" => "record stop",
        "device_files" => "files",
        "device_ports" => "ports",
        "device_adb" => "adb",
        RUN_IN_GUEST => "shell",
        SAVE_BASELINE => "save-baseline",
        "disconnect_device" | "disconnect" => "disconnect",
        other => other,
    };
    format!("device {word}")
}

/// `device uninstall` is one command. On a lab phone it is a tool of its own, which goes with the
/// permission to install; on another device it is a step of [`guest::APP`].
fn on_a_phone(tool: &str, mut arguments: Map<String, Value>) -> (&str, Map<String, Value>) {
    if tool == guest::APP
        && arguments
            .get("action")
            .is_some_and(|name| name == "uninstall")
    {
        arguments.remove("action");
        return (tether_hub_link::agent::UNINSTALL_APP, arguments);
    }
    (tool, arguments)
}

/// The words of one call: three tools hold many commands, and the action says which it is.
pub(super) fn label(tool: &str, arguments: &Map<String, Value>) -> String {
    guest::word(tool, arguments).map_or_else(|| command(tool), |word| format!("device {word}"))
}

/// What `device shell` sends: the words, what the command reads as base64, and the time limit.
pub(super) fn shell_arguments(words: &[String], input: &[u8], seconds: u64) -> Map<String, Value> {
    Map::from_iter([
        ("command".into(), json!(words)),
        ("input".into(), json!(STANDARD.encode(input))),
        ("seconds".into(), json!(seconds)),
    ])
}

fn shell_command(mut arguments: Map<String, Value>) -> Option<Command> {
    let words = serde_json::from_value(arguments.remove("command")?).ok()?;
    let input = STANDARD.decode(arguments.get("input")?.as_str()?).ok()?;
    let seconds = u32::try_from(arguments.get("seconds")?.as_u64()?).ok()?;
    Some(Command {
        words,
        input,
        seconds,
    })
}

/// MCP wording, with tool names replaced by the commands that do the same.
fn translate(message: &str) -> String {
    if message == "Check the sessionId, enabled tools and arguments." {
        return "Check the command's arguments.".into();
    }
    let mut text = message.to_owned();
    for (tool, word) in [
        ("connect_device", "device connect"),
        ("disconnect_device", "device disconnect"),
        ("query_ui_tree", "device elements"),
        ("boot_device", "device boot"),
        ("install_app", "device install"),
        ("sessionId", "session"),
    ] {
        text = text.replace(tool, word);
    }
    text
}

fn missing_permission(tool: &str, arguments: &Map<String, Value>) -> String {
    let flag = match tool {
        "screenshot" => "--allow-screenshots",
        "install_app" => "--allow-installs",
        "start_recording" | "stop_recording" => "--allow-recordings",
        "restart_with_build" => "--allow-installs and --allow-clear-state",
        "uninstall_app" => "--allow-installs",
        "device_files" => "--allow-files FOLDER",
        "device_ports" => "--allow-ports",
        "device_adb" => "--allow-adb",
        guest::APP | guest::STATE => "--allow-device-changes",
        guest::LOGS => "--allow-logs",
        RUN_IN_GUEST => "--allow-guest-commands",
        SAVE_BASELINE => "--allow-save-baseline",
        _ => return "Check the command's arguments.".into(),
    };
    format!(
        "This session was connected without {flag}. Permissions are fixed when connecting: disconnect, then connect again with {flag} to use {}.",
        label(tool, arguments)
    )
}

async fn hold(
    mut config: Config,
    token: String,
    store: Store,
    listener: std::os::unix::net::UnixListener,
    mut ready: Ready,
    parent: Option<rustix::process::Pid>,
) -> i32 {
    let mut record = Record {
        name: config.name.clone(),
        state: "connecting".into(),
        version: VERSION.into(),
        pid: std::process::id(),
        pid_started: process_start(std::process::id()),
        hub: Some(config.origin.clone()),
        since: now(),
        session_id: Some(config.session_id.clone()).filter(|id| !id.is_empty()),
        revision: Some(config.revision.clone()).filter(|revision| !revision.is_empty()),
        booking_id: config.booking_id.clone(),
        run_id: config.run_id.clone(),
        agent_label: config.agent_label.clone(),
        device: config.device.clone(),
        platform: config.platform.clone(),
        host: config.host.clone(),
        host_system: config.host_system.clone(),
        keep: config.keep,
        idle_seconds: config.idle_seconds,
        idle_limit_seconds: config.idle_limit_seconds,
        physical: config.physical,
        bound_pid: config.bind_pid.map(|(pid, _)| pid),
        permissions: config.permissions.names(),
        ..Record::default()
    };
    let _ = store.write(&record);
    log("connecting");
    let agent = crate::caller::shared(config.agent_label.clone());
    let hub = match Hub::start(&config.origin, &token, config.physical, agent.clone()) {
        Ok(hub) => hub,
        Err(message) => return give_up(&store, &mut record, &mut ready, message.into()),
    };
    let Some(devices) = Devices::new(
        &config.origin,
        &token,
        config.permissions.screenshots,
        config.permissions.access(config.physical),
    ) else {
        return give_up(
            &store,
            &mut record,
            &mut ready,
            "Invalid hub origin or TLS configuration.".into(),
        );
    };
    drop(token);
    let devices = devices.with_agent_label(agent);
    if let Some(seconds) = config.start_seconds {
        devices.note_longest_start(&config.session_id, seconds);
    }
    let stop = CancellationToken::new();
    listen_for_signals(stop.clone());
    let cancel = CancellationToken::new();
    let parent_gone = async {
        loop {
            sleep(Duration::from_millis(500)).await;
            if rustix::process::getppid() != parent {
                return;
            }
        }
    };
    let mut said = Said::new(&mut ready, &store, &mut record);
    let connected = tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Problem::new(Code::HoldEnded, "Stopped by a signal before the device was held.")),
        _ = parent_gone => Err(Problem::new(Code::HoldEnded, "The connect command was interrupted.")),
        result = connect(&mut config, &hub, &devices, &cancel, &mut said) => result,
    };
    let receipt = match connected {
        Ok(receipt) => receipt,
        Err(problem) => {
            cancel.cancel();
            note_device(&mut record, &config);
            if timeout(Duration::from_secs(20), devices.connected())
                .await
                .unwrap_or(false)
            {
                let _ = timeout(
                    Duration::from_secs(15),
                    devices.call(
                        "disconnect_device",
                        json!({"sessionId":config.session_id})
                            .as_object()
                            .unwrap()
                            .clone(),
                        &CancellationToken::new(),
                    ),
                )
                .await;
            }
            // One it was given stays with whoever made it: somebody else may hold its device.
            let own = config.booking_id.as_ref();
            if let Some(booking) = own.filter(|_| !config.existing_booking) {
                let _ = timeout(
                    Duration::from_secs(10),
                    hub.booking("cancel", booking, Value::Null),
                )
                .await;
            }
            return give_up(&store, &mut record, &mut ready, problem);
        }
    };
    record.state = "held".into();
    note_device(&mut record, &config);
    record.connected_at = Some(now());
    record.watch_url = receipt.watch_url;
    let total = apply_receipt(
        &mut record,
        &receipt.booking,
        config.lease_seconds.unwrap_or(USUAL_CEILING),
    );
    record.metadata_ignored = receipt.metadata_ignored;
    let _ = store.write(&record);
    log("held");
    let holder = Arc::new(Holder {
        config,
        devices,
        hub,
        store,
        record: Mutex::new(record.clone()),
        cancel,
        ended: CancellationToken::new(),
        reason: Mutex::new(None),
        ending: AtomicBool::new(false),
        last_command: Mutex::new(Instant::now()),
        action: tokio::sync::Mutex::new(()),
        disconnecting: AtomicBool::new(false),
        staying: AtomicBool::new(false),
        saving: AtomicBool::new(false),
        releasing: AtomicBool::new(false),
        lease: Mutex::new((receipt.attached, total)),
        step: total.max(1),
    });
    let mut answer = serde_json::to_value(&record).unwrap_or_default();
    answer["ok"] = json!(true);
    if !ready.send(&answer) {
        holder.end("The connect command was interrupted.");
    }
    let (code, answers) = serve(holder.clone(), listener, stop).await;
    finish(&holder, answers).await;
    code
}

fn give_up(store: &Store, record: &mut Record, ready: &mut Ready, problem: Problem) -> i32 {
    record.state = "ended".into();
    record.ended_at = Some(now());
    record.reason = Some(problem.message().to_owned());
    let code = problem.exit_status();
    let _ = store.write(record);
    log("connect failed");
    ready.fail(problem);
    code
}

/// Writes down which device it is, where the hub chose it.
fn note_device(record: &mut Record, config: &Config) {
    if config.session_id.is_empty() {
        return;
    }
    record.session_id = Some(config.session_id.clone());
    record.revision = Some(config.revision.clone());
    record.device = config.device.clone();
    record.platform = config.platform.clone();
    record.host = config.host.clone();
    record.idle_seconds = config.idle_seconds;
    record.idle_limit_seconds = config.idle_limit_seconds;
    record.physical = config.physical;
}

/// Takes over the device a booking got, where the command named none.
fn take_device(config: &mut Config, receipt: &Value) -> Result<(), Problem> {
    if config.install_url.is_some() {
        if !crate::choosing::apk_target(&receipt["device"]) {
            return Err(Problem::new(
                Code::WrongTarget,
                "The booking does not confirm an Android emulator. Nothing was installed.",
            ));
        }
        if !config.session_id.is_empty()
            && (receipt["sessionId"] != config.session_id || receipt["revision"] != config.revision)
        {
            return Err(Problem::new(
                Code::Changed,
                "The booking does not confirm the named session and revision. Nothing was installed.",
            ));
        }
    }
    if config.keeps_nothing && receipt["retention"] != tether_hub_link::choice::KEEP_NOTHING {
        return Err(Problem::new(
            Code::Changed,
            "The booking did not confirm retention none. No device was attached.",
        ));
    }
    if !config.session_id.is_empty() {
        // Older hubs omit one or both fields. Always attach with the original
        // pin, and never consume a supplied booking if it contradicts that pin.
        if config.existing_booking
            && (receipt
                .get("sessionId")
                .is_some_and(|id| id != config.session_id.as_str())
                || receipt
                    .get("revision")
                    .is_some_and(|rev| rev != config.revision.as_str()))
        {
            return Err(Problem::new(
                Code::Changed,
                "The booking does not match the supplied session and revision. No device was attached.",
            ));
        }
        return Ok(());
    }
    let id = |key: &str| {
        receipt[key]
            .as_str()
            .filter(|id| crate::fleet_mcp::devices::valid_session(id))
            .map(str::to_owned)
    };
    let (Some(session), Some(revision)) = (id("sessionId"), id("revision")) else {
        return Err(Problem::new(
            Code::HubTooOld,
            "This hub does not say which device the booking got. Pass --session and --revision too, or update the hub.",
        ));
    };
    (config.session_id, config.revision) = (session, revision);
    let device = &receipt["device"];
    let text = |key: &str| device[key].as_str().map(super::client::clean);
    config.device = text("name");
    config.host = text("host");
    config.platform = text("platform").map(|platform| match text("osVersion") {
        Some(version) => format!("{platform} {version}"),
        None => platform,
    });
    config.physical |= device["kind"] == "physical";
    Ok(())
}

/// What the device's listing says about its Mac's limits. A token that may not list devices, such
/// as the secret of a booking that was handed over, gets the usual ones.
async fn read_limits(config: &mut Config, hub: &Hub, devices: &Devices) {
    let session = config.session_id.clone();
    let row = hub.ask(move |client| {
        let page = crate::library::list(client, "devices", &Map::new())?;
        let rows = page["items"].as_array().into_iter().flatten();
        Ok(rows
            .filter(|row| row["sessionId"] == session.as_str())
            .map(|row| {
                (
                    row["idleTimeoutSeconds"].as_u64(),
                    row["startSeconds"].as_u64(),
                )
            })
            .next())
    });
    if let Ok(Ok(Some((idle, start)))) = timeout(Duration::from_secs(10), row).await {
        config.idle_limit_seconds = idle;
        config.start_seconds = start;
        if let Some(seconds) = start {
            devices.note_longest_start(&config.session_id, seconds);
        }
    }
}

/// Fills the lease from the receipt and returns its total. Times are shown on this machine's
/// clock, counted from the attachment, never from the hub's `expiresAt`.
fn apply_receipt(record: &mut Record, receipt: &Value, lease: u64) -> u64 {
    let total = receipt["leaseSeconds"].as_u64().unwrap_or(lease);
    record.lease_seconds = Some(total);
    record.expires_at = record.connected_at.map(|start| start + total as i64);
    record.max_lease_seconds = receipt["maxLeaseSeconds"].as_u64().or(Some(total));
    if let Some(queue) = receipt["queueMs"].as_u64() {
        record.queue_ms = Some(queue);
    }
    total
}

struct Connected {
    metadata_ignored: bool,
    booking: Value,
    attached: Instant,
    watch_url: Option<String>,
}

/// What a new booking asks for, without how long it waits.
pub(super) fn selection(config: &Config) -> Value {
    let mut selection = match &config.criteria {
        Some(criteria) => json!({"match":criteria}),
        None => json!({"sessionId":config.session_id,"revision":config.revision}),
    };
    if !config.pinned_filters.is_empty() {
        selection["filters"] = Value::Object(config.pinned_filters.clone());
    }
    if let Some(require) = &config.pinned_require {
        selection["require"] = json!(require);
    }
    if let Some(tier) = &config.service_tier {
        selection["serviceTier"] = tier.clone();
    }
    if let Some(label) = &config.label {
        selection["label"] = json!(label);
    }
    if config.keeps_nothing {
        selection["retention"] = json!(tether_hub_link::choice::KEEP_NOTHING);
    }
    if !config.meta.is_empty() {
        selection["meta"] = json!(config.meta);
    }
    // Left out, the hub's own default applies.
    if let Some(lease) = config.lease_seconds {
        selection["leaseSeconds"] = json!(lease);
    }
    if let Some(run) = &config.run_id {
        selection["runId"] = json!(run);
    }
    if let Some(max) = config.max_lease_seconds {
        selection["maxLeaseSeconds"] = json!(max);
    }
    if !config.metadata.is_empty() {
        selection["metadata"] = json!(config.metadata);
    }
    selection
}

/// Why a booking that is over never had its device.
pub(super) fn not_got(config: &Config, receipt: &Value) -> Problem {
    let Some(status) = receipt["status"].as_str() else {
        return Problem::new(Code::ConnectionLost, "Invalid booking receipt.");
    };
    if matches!(status, "attached" | "attaching") {
        return Problem::new(
            Code::AlreadyAttached,
            "This booking is already attached, and a booking attaches only once. Make a new booking.",
        );
    }
    let code = ended_code(receipt);
    let message = operator_ended(receipt)
        .or_else(|| not_made(receipt))
        .unwrap_or_else(|| config.says(not_reserved(status, code)));
    Problem::new(code, message)
}

/// Books the device, or reads the booking made before, and waits until it is reserved. The flag
/// says that the hub had no use for the metadata.
async fn reserve(config: &Config, id: &str, hub: &Hub) -> Result<(Value, bool), Problem> {
    let mut receipt = if config.existing_booking {
        hub.booking("status", id, Value::Null).await?
    } else {
        let mut selection = selection(config);
        if let Some(wait) = config.wait_seconds {
            selection["waitSeconds"] = json!(wait);
        }
        log("booking");
        let mut created = hub.booking("create", id, selection.clone()).await;
        if let Err(error) = &created
            && config.lease_seconds.is_none()
            && (error.is(Code::NoDefaultLength)
                || error.status == Some(400) && !error.refusal.named)
        {
            // A hub without a default length refuses a booking that names none and records
            // nothing, so the same ID may ask again. An older hub does not name the reason; any
            // other fault is then refused again.
            selection["leaseSeconds"] = json!(config.usual_lease_seconds);
            created = hub.booking("create", id, selection).await;
        }
        match created {
            Ok(receipt) => receipt,
            // The reply was lost or refused: look up the original ID once, never create another.
            Err(error) => hub
                .booking("status", id, Value::Null)
                .await
                .map_err(|_| error)?,
        }
    };
    let ignored = receipt["metadata"] == tether_hub_link::metadata::IGNORED;
    // A booking made elsewhere waits as long as it was told to there, and one that named no wait
    // as long as its receipt says.
    let wait = match config.existing_booking {
        true => LONGEST_WAIT_SECONDS,
        false => (config.wait_seconds)
            .or(receipt["waitSeconds"].as_u64())
            .unwrap_or(0),
    };
    let mut deadline = Instant::now() + Duration::from_secs(wait + 30);
    let mut preparing = false;
    loop {
        // The wait is over once a Mac makes the device: that has its own limit.
        if let Some(left) = creation::time_left(&receipt).filter(|_| !preparing) {
            log("preparing");
            preparing = true;
            deadline = Instant::now() + left;
        }
        match receipt["status"].as_str() {
            Some("reserved") => return Ok((receipt, ignored)),
            Some("pending" | "preparing") if Instant::now() < deadline => {
                if !preparing {
                    log("queued");
                }
                receipt = hub.booking("status", id, json!({"waitSeconds":5})).await?;
            }
            Some("preparing") => {
                return Err(Problem::new(
                    Code::CreateTimedOut,
                    Code::CreateTimedOut.meaning(),
                ));
            }
            Some("pending") => {
                return Err(Problem::new(
                    Code::QueueExpired,
                    "The device was not free in time.",
                ));
            }
            _ => return Err(not_got(config, &receipt)),
        }
    }
}

async fn connect(
    config: &mut Config,
    hub: &Hub,
    devices: &Devices,
    cancel: &CancellationToken,
    said: &mut Said<'_>,
) -> Result<Connected, Problem> {
    let chosen_here = !config.session_id.is_empty();
    // Downloaded before the device is booked: a download that fails holds nothing.
    let mut wanted = Map::new();
    if let Some(address) = &config.install_url {
        log("downloading");
        wanted.insert("installUrl".into(), json!(address));
        if let Some(digest) = &config.install_sha256 {
            wanted.insert("installSha256".into(), json!(digest));
        }
    }
    let install = match devices.fetch_install(&mut wanted, cancel).await {
        Ok(install) => install,
        Err(answer) => {
            return Err(match *answer {
                Ok(result) => Problem::of_call(
                    reason(&result),
                    content(&result)
                        .0
                        .unwrap_or_else(|| "Nothing was downloaded.".into()),
                ),
                Err(error) => Problem::new(Code::Usage, translate(&error.message)),
            });
        }
    };
    let mut attach = json!({});
    let (receipt, ignored) = match config.booking_id.clone() {
        Some(id) => {
            let (receipt, ignored) = match config.borrow.clone() {
                Some(borrow) => line::wait(config, &borrow, hub, said).await?,
                None => reserve(config, &id, hub).await?,
            };
            take_device(config, &receipt)?;
            if config.borrow.is_some() {
                said.now(json!({"stage": "connecting", "device": receipt["device"]}));
            }
            attach["bookingId"] = json!(config.booking_id);
            if config.existing_booking && receipt["serviceTier"]["asked"].is_object() {
                config.service_tier = Some(receipt["serviceTier"]["asked"].clone());
            }
            if let Some(tier) = &config.service_tier {
                attach["serviceTier"] = tier.clone();
            }
            (receipt, ignored)
        }
        None => {
            if let Some(wait) = config.wait_seconds.filter(|wait| *wait > 0) {
                attach["waitSeconds"] = json!(wait);
            }
            if !config.metadata.is_empty() {
                attach["metadata"] = json!(config.metadata);
            }
            (Value::Null, false)
        }
    };
    attach["sessionId"] = json!(config.session_id);
    attach["revision"] = json!(config.revision);
    log("attaching");
    if let Some(typing) = &config.typing {
        attach["typing"] = json!(typing);
    }
    let result = devices
        .call_installing(
            "connect_device",
            attach.as_object().unwrap().clone(),
            install,
            cancel,
        )
        .await
        .map_err(|error| Problem::new(Code::Usage, translate(&error.message)))?;
    let attached = Instant::now();
    let (text, error) = content(&result);
    if error || !devices.connected().await {
        return Err(Problem::of_call(
            reason(&result),
            translate(&text.unwrap_or_else(|| "The Mac did not grant the device.".into())),
        ));
    }
    let ready: Value = text
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    if !chosen_here {
        read_limits(config, hub, devices).await;
    }
    // What `borrow` says about the end of the hold is then the time that counts.
    if config.borrow.is_some() {
        config.idle_seconds =
            (config.idle_seconds).map(|idle| idle.min(idle_limit(config).as_secs()));
    }
    // A device in another tier restarts, and only now that nobody else holds it.
    if config.boot || config.service_tier.is_some() {
        log("booting");
        let result = devices
            .call(
                "boot_device",
                json!({"sessionId":config.session_id})
                    .as_object()
                    .unwrap()
                    .clone(),
                cancel,
            )
            .await
            .map_err(|error| Problem::new(Code::Usage, translate(&error.message)))?;
        let (text, error) = content(&result);
        if error || !devices.connected().await {
            return Err(Problem::of_call(
                reason(&result),
                format!(
                    "The device did not boot: {}",
                    translate(&text.unwrap_or_else(|| "no answer.".into()))
                ),
            ));
        }
    }
    let booking = match &config.booking_id {
        Some(id) => hub
            .booking("status", id, Value::Null)
            .await
            .unwrap_or(receipt),
        None => receipt,
    };
    Ok(Connected {
        // A direct claim says so in its own answer.
        metadata_ignored: ignored || ready["note"] == tether_hub_link::metadata::IGNORED_NOTE,
        booking,
        attached,
        watch_url: ready["watchUrl"].as_str().map(str::to_owned),
    })
}

fn listen_for_signals(stop: CancellationToken) {
    use tokio::signal::unix::{SignalKind, signal};
    for kind in [
        SignalKind::terminate(),
        SignalKind::interrupt(),
        SignalKind::hangup(),
    ] {
        if let Ok(mut stream) = signal(kind) {
            let stop = stop.clone();
            tokio::spawn(async move {
                stream.recv().await;
                stop.cancel();
            });
        }
    }
}

async fn serve(
    holder: Arc<Holder>,
    listener: std::os::unix::net::UnixListener,
    stop: CancellationToken,
) -> (i32, JoinSet<()>) {
    let mut answers = JoinSet::new();
    let Ok(listener) = tokio::net::UnixListener::from_std(listener) else {
        holder.end("Cannot listen on the device session's socket.");
        return (exit::USAGE, answers);
    };
    tokio::spawn(watch(holder.clone()));
    if holder.config.keep {
        tokio::spawn(keep(holder.clone()));
    }
    if holder.config.borrow.as_ref().is_some_and(|it| it.command) {
        tokio::spawn(stay(holder.clone()));
    }
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => {
                holder.end("Stopped by a signal.");
                break;
            }
            _ = holder.ended.cancelled() => break,
            accepted = listener.accept() => {
                while answers.try_join_next().is_some() {}
                if let Ok((mut stream, _)) = accepted {
                    if answers.len() < MAX_CONNECTIONS {
                        answers.spawn(answer(holder.clone(), stream));
                    } else {
                        let busy = refused(Code::SessionBusy, "Too many commands are waiting. Try again when one finishes.");
                        let _ = timeout(
                            Duration::from_secs(1),
                            tether_hub_link::agent::send(&mut stream, &busy, MAX_ANSWER),
                        )
                        .await;
                    }
                }
            }
            _ = tick.tick() => {
                // The hub ends the hold at its limit; this is the fallback if that word is lost.
                if holder.lease_left().0 <= -LIMIT_GRACE
                    && !holder.saving.load(Ordering::SeqCst)
                {
                    holder.end(match holder.config.booking_id {
                        Some(_) => "The booking reached its time limit.",
                        None => "The hold reached its time limit (--lease-seconds).",
                    });
                }
                // Idle time does not run while an action does, nor while the command does that the
                // hold is for.
                let command = (holder.config.borrow.as_ref()).is_some_and(|it| it.command);
                if command || holder.action.try_lock().is_err() {
                    *holder.last_command.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                } else if let Some(idle) = holder.config.idle_seconds {
                    let last = *holder.last_command.lock().unwrap_or_else(|e| e.into_inner());
                    if last.elapsed() >= Duration::from_secs(idle) {
                        holder.end(match holder.config.borrow {
                            Some(_) => format!("Nobody used it for {idle} seconds, so it was given back."),
                            None => format!("No command came for {idle} seconds (--idle)."),
                        });
                    }
                }
                if let Some((pid, started)) = holder.config.bind_pid
                    && !process_alive(pid, started)
                {
                    holder.end(match command {
                        true => "The command that borrowed it is gone.".into(),
                        false => format!("Process {pid} exited (--bind-pid)."),
                    });
                }
            }
        }
    }
    (exit::OK, answers)
}

/// Notices a release that happened without a command: expiry, takeover, revocation, a hub restart
/// or a Mac that went away. Reading the receipt is not device activity and does not keep the
/// hold alive on the Mac.
async fn watch(holder: Arc<Holder>) {
    let ended = |status: &str| {
        let last = *holder
            .last_command
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let why = hold_ended(status, last.elapsed(), idle_limit(&holder.config));
        holder.end(holder.config.says(why));
    };
    loop {
        tokio::select! {
            _ = holder.ended.cancelled() => return,
            _ = sleep(next_check(holder.step, holder.lease_left().0)) => {}
        }
        let checked = match &holder.config.booking_id {
            Some(id) => holder.hub.booking("status", id, Value::Null).await,
            None => holder
                .hub
                .phone_is_free(&holder.config.session_id)
                .await
                .map(|free| {
                    if free {
                        json!({"status":"ended"})
                    } else {
                        Value::Null
                    }
                }),
        };
        if holder.saving.load(Ordering::SeqCst) {
            // The command that asked reads the booking itself and ends the session.
            continue;
        }
        match checked {
            Ok(receipt) => match receipt["status"].as_str() {
                Some("attached") => {
                    // `bookings renew` elsewhere, or a renewal whose reply was lost. A booking's
                    // time only grows, so a smaller number is an older answer.
                    if let Some(total) = receipt["leaseSeconds"].as_u64()
                        && total > holder.lease_left().1
                    {
                        holder.set_lease(total);
                    }
                }
                Some(status) => {
                    match operator_ended(&receipt) {
                        Some(message) => holder.end(message),
                        None => ended(status),
                    }
                    return;
                }
                None => {}
            },
            Err(error) => {
                if let Some(reason) = hub_refusal(&error) {
                    holder.end(reason);
                    return;
                }
                log("booking check failed");
            }
        }
    }
}

/// `--keep`: when half a lease is left, ask for one more, up to the ceiling. Counted on this
/// machine's monotonic clock from the attachment, so a clock that is off does not matter.
async fn keep(holder: Arc<Holder>) {
    let Some(booking) = holder.config.booking_id.clone() else {
        return;
    };
    let step = holder.step;
    let max = holder
        .record
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .max_lease_seconds
        .unwrap_or(step);
    loop {
        tokio::select! {
            _ = holder.ended.cancelled() => return,
            _ = sleep(Duration::from_secs(1)) => {}
        }
        let (left, total) = holder.lease_left();
        if total >= max {
            return;
        }
        if left > (step / 2) as i64 || holder.saving.load(Ordering::SeqCst) {
            continue;
        }
        let next = (total + step).min(max);
        match holder
            .hub
            .booking("renew", &booking, json!({"leaseSeconds":next}))
            .await
        {
            Ok(receipt) => {
                log("renewed");
                holder.set_lease(receipt["leaseSeconds"].as_u64().unwrap_or(next));
                holder.update(|record| record.renewal_problem = None);
            }
            Err(error) => {
                log("renewal failed");
                if holder.saving.load(Ordering::SeqCst) {
                    continue;
                }
                if let Some(reason) = hub_refusal(&error) {
                    holder.end(reason);
                    return;
                }
                let sentence: String = error
                    .message()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(300)
                    .collect();
                holder.update(|record| {
                    record.renewal_problem = Some(format!("The hub refused a renewal: {sentence}"))
                });
                sleep(booking_poll(step)).await;
            }
        }
    }
}

/// A hold for one command says to the Mac that it is used as often as the Mac needs to hear it.
async fn stay(holder: Arc<Holder>) {
    let every = (idle_limit(&holder.config) / 3).min(Duration::from_secs(60));
    loop {
        tokio::select! {
            _ = holder.ended.cancelled() => return,
            () = sleep(every) => holder.stay().await,
        }
    }
}

async fn answer(holder: Arc<Holder>, mut stream: tokio::net::UnixStream) {
    use tether_hub_link::agent::{receive, send};
    if super::wire::peer_uid(&stream).ok() != Some(rustix::process::geteuid().as_raw()) {
        log("refused a connection from another user");
        return;
    }
    let Ok(Ok(call)) = timeout(
        Duration::from_secs(10),
        receive::<Call>(&mut stream, MAX_CALL),
    )
    .await
    else {
        return;
    };
    let reply = if call.version != VERSION {
        refused(
            Code::Usage,
            format!(
                "This device session was connected with tether-fleet {VERSION}, and this command is {}. Use tether-fleet {VERSION}, or stop the holder (process {}): it disconnects first.",
                if call.version.len() <= 32
                    && call
                        .version
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
                {
                    call.version.as_str()
                } else {
                    "another version"
                },
                std::process::id()
            ),
        )
    } else if holder.ending.load(Ordering::SeqCst) || holder.ended.is_cancelled() {
        if call.tool == "disconnect" {
            holder.already_ending()
        } else {
            refused(Code::HoldEnded, holder.ending_sentence())
        }
    } else {
        *holder
            .last_command
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let action = label(&call.tool, &call.arguments);
        let reply = holder.act(&call.tool, call.arguments, &mut stream).await;
        log(&format!("{action} {}", reply.outcome));
        // A refusal changed nothing on the device and must not hide the action that runs.
        if reply.outcome != "refused" {
            holder.update(|record| {
                record.last_action = Some(LastAction {
                    action: action.clone(),
                    outcome: reply.outcome.clone(),
                    at: now(),
                });
            });
        }
        *holder
            .last_command
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        reply
    };
    let _ = timeout(
        Duration::from_secs(15),
        send(&mut stream, &reply, MAX_ANSWER),
    )
    .await;
}

/// Ends the hold: cancel what runs, release the device, cancel the booking, say why.
async fn finish(holder: &Holder, mut answers: JoinSet<()>) {
    holder.ending.store(true, Ordering::SeqCst);
    holder.cancel.cancel();
    // Commands already running get their answer before the device is released.
    let _ = timeout(Duration::from_secs(20), async {
        while answers.join_next().await.is_some() {}
    })
    .await;
    answers.abort_all();
    let reason = holder
        .reason
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| "The holder stopped.".into());
    // An action that did not stop keeps the device; then this process ending closes the
    // connection, which releases it on the Mac. "Cannot tell" is never taken for "released".
    if let Ok(_idle) = timeout(Duration::from_secs(5), holder.action.lock()).await
        && holder.connected().await
    {
        let _ = timeout(
            Duration::from_secs(15),
            holder.devices.call(
                "disconnect_device",
                holder.arguments(Map::new()),
                &CancellationToken::new(),
            ),
        )
        .await;
    }
    if let Some(booking) = &holder.config.booking_id {
        let _ = timeout(
            Duration::from_secs(10),
            holder.hub.booking("cancel", booking, Value::Null),
        )
        .await;
    }
    holder.update(|record| {
        record.state = "ended".into();
        record.ended_at = Some(now());
        record.reason = Some(reason.clone());
        record.adb = None;
        // An action that never answered must not look as if it still ran.
        if let Some(last) = &mut record.last_action
            && last.outcome == "running"
        {
            last.outcome = "unknown".into();
        }
    });
    log("ended");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interrupted_save_names_the_original_booking() {
        let answer = interrupted_save(Some("original"));
        let text = answer.text.unwrap();
        assert!(text.contains("tether-fleet bookings status original"));
        assert!(text.contains("baseline.asked"));
        assert!(text.contains("Do not repeat the save"));
        assert_eq!(answer.problem.unwrap()["retryable"], false);
    }

    #[test]
    fn messages_name_commands_and_permissions_instead_of_mcp_tools() {
        assert_eq!(
            translate("Call connect_device for this sessionId first."),
            "Call device connect for this session first."
        );
        let missing = |tool| missing_permission(tool, &Map::new());
        assert!(missing("screenshot").contains("--allow-screenshots"));
        assert!(missing(RUN_IN_GUEST).contains("--allow-guest-commands to use device shell"));
        assert!(missing(guest::LOGS).contains("--allow-logs"));
        assert!(
            missing(SAVE_BASELINE).contains("--allow-save-baseline to use device save-baseline")
        );
        let grant = Map::from_iter([("action".into(), json!("grant_permission"))]);
        assert!(
            missing_permission(guest::APP, &grant)
                .contains("--allow-device-changes to use device permissions grant")
        );
        assert_eq!(label("tap", &grant), "device tap");
        assert!(missing("install_app").contains("device install"));
        assert!(missing("restart_with_build").contains("--allow-clear-state"));
        assert!(missing("device_files").contains("--allow-files FOLDER"));
        assert!(missing("device_ports").contains("--allow-ports"));
        assert!(missing("device_adb").contains("--allow-adb"));
        assert_eq!(command("restart_with_build"), "device restart");
        assert_eq!(command("hide_keyboard"), "device keyboard hide");
        assert!(booking_ended("busy").contains("--wait"));
        assert_eq!(booking_ended("<script>"), "The booking ended.");
        let answered = |status| Problem::answered(status, Refusal::read(status, b""), "x");
        assert!(hub_refusal(&answered(401)).is_some());
        assert!(hub_refusal(&answered(404)).is_some());
        assert!(hub_refusal(&answered(503)).is_none());
        assert!(hub_refusal(&Problem::new(Code::HubUnreachable, "x")).is_none());
    }

    #[test]
    fn the_receipt_names_the_device_only_where_the_command_did_not() {
        let config = |session: &str| -> Config {
            serde_json::from_value(json!({
                "name":"phone","origin":"https://example.com","sessionId":session,"revision":"",
                "existingBooking":false,"usualLeaseSeconds":600,"waitSeconds":0,"boot":false,
                "keep":false,"permissions":Permissions::default(),
            }))
            .unwrap()
        };
        let (id, revision) = ("a".repeat(43), "r".repeat(43));
        let receipt = json!({"sessionId":id,"revision":revision,"device":{"name":"Test iPhone",
            "host":"Lab Mac","platform":"iOS","osVersion":"26.0","kind":"physical"}});
        let mut chosen = config("");
        take_device(&mut chosen, &receipt).unwrap();
        assert_eq!((&chosen.session_id, &chosen.revision), (&id, &revision));
        assert_eq!(chosen.device.as_deref(), Some("Test iPhone"));
        assert_eq!(chosen.platform.as_deref(), Some("iOS 26.0"));
        assert!(chosen.physical);
        let mut named = config("mine");
        take_device(&mut named, &receipt).unwrap();
        assert_eq!(named.session_id, "mine");
        // A supplied session cannot bypass the APK target check, even on an older hub.
        for session in ["", &id] {
            let mut apk = config(session);
            apk.revision = revision.clone();
            apk.install_url = Some("https://example.com/app.apk".into());
            let mut booked = receipt.clone();
            for device in [
                Value::Null,
                json!({"platform":"iOS","kind":"simulator"}),
                json!({"platform":"Android","kind":"physical"}),
                json!({"platform":"iOS","kind":"emulator"}),
                json!({"kind":"emulator"}),
            ] {
                booked["device"] = device;
                let error = take_device(&mut apk, &booked).unwrap_err();
                assert!(error.message().contains("Android emulator"));
                assert_eq!(apk.session_id, session);
            }
            booked["device"] = json!({"platform":"Android","kind":"emulator"});
            if !session.is_empty() {
                for field in ["sessionId", "revision"] {
                    let mut changed = booked.clone();
                    changed[field] = json!("z".repeat(43));
                    assert!(take_device(&mut apk, &changed).is_err());
                    assert_eq!(apk.session_id, session);
                }
            }
            take_device(&mut apk, &booked).unwrap();
            assert_eq!((&apk.session_id, &apk.revision), (&id, &revision));
        }
        // An older hub says nothing, and nothing is guessed.
        let mut older = config("");
        assert!(take_device(&mut older, &json!({"status":"reserved"})).is_err());
        assert!(older.session_id.is_empty());
    }

    #[test]
    fn a_booking_that_ended_early_has_the_receipts_code_or_one_from_its_status() {
        let code = |receipt: Value| ended_code(&receipt);
        assert_eq!(
            code(json!({"status":"busy","code":"account_full"})),
            Code::AccountFull
        );
        assert_eq!(code(json!({"status":"busy"})), Code::DeviceBusy);
        assert_eq!(
            not_reserved("busy", Code::RunningLimit),
            "The Mac runs as many simulators and emulators as it allows. Pass --wait SECONDS to queue for the device."
        );
        assert_eq!(
            not_reserved("busy", Code::QueueFull),
            "The Mac's queue is full. Try again later."
        );
        assert_eq!(
            not_reserved("busy", Code::Held),
            "The device is busy. Pass --wait SECONDS to queue for it."
        );
        assert_eq!(
            not_reserved("unavailable", Code::HostOffline),
            booking_ended("unavailable")
        );
        assert_eq!(code(json!({"status":"expired"})), Code::QueueExpired);
        assert_eq!(
            code(json!({"status":"unavailable","code":"a_later_word"})),
            Code::HostOffline
        );
        assert_eq!(code(json!({"status":"unconfirmed"})), Code::HoldEnded);
    }

    #[test]
    fn a_device_that_was_not_made_says_why() {
        let said = |code: &str, reason: Value| {
            let status = json!({"status":"unavailable","code":code,"creation":{"reason":reason}});
            not_made(&status)
        };
        assert_eq!(
            said("create_failed", json!("low_disk")).unwrap(),
            "The Mac could not make the device. It is low on disk space."
        );
        for reason in [json!("a_later_word"), Value::Null] {
            assert_eq!(
                said("create_failed", reason).unwrap(),
                "The Mac could not make the device. It gave no reason."
            );
        }
        assert_eq!(
            said("create_timed_out", json!("timed_out")).unwrap(),
            Code::CreateTimedOut.meaning()
        );
        assert_eq!(said("host_offline", Value::Null), None);
    }

    #[test]
    fn a_system_that_was_not_installed_says_who_has_to_act() {
        let said = |status: &str, code: &str, state: Option<&str>| {
            let mut receipt = json!({"status": status, "code": code});
            if let Some(state) = state {
                receipt["download"] = json!({"platform": "ios", "version": "27.1", "state": state});
            }
            not_made(&receipt)
        };
        let failed = |code: &str| said("unavailable", code, Some("failed")).unwrap();
        assert!(failed("install_failed").contains("ten minutes"));
        assert!(failed("install_timeout").contains("An administrator"));
        for code in ["insufficient_disk", "licence_not_accepted", "tools_missing"] {
            assert!(failed(code).contains("Its owner has to"), "{code}");
        }
        // One that failed for another booking before was never this one's to show.
        assert!(said("unavailable", "install_failed", None).is_some());
        assert_eq!(said("unavailable", "insufficient_disk", None), None);
        assert_eq!(
            said("expired", "queue_expired", Some("installing")).unwrap(),
            NOT_INSTALLED_YET
        );
        assert_eq!(said("expired", "queue_expired", Some("installed")), None);
        assert_eq!(said("expired", "queue_expired", None), None);
    }

    #[test]
    fn a_refusal_of_the_channel_keeps_its_code_and_does_not_borrow_the_hubs_meaning() {
        let refused = |tool: &str, code: &str| {
            let message = json!({"code":code,"message":"Why."}).to_string();
            let mut result =
                CallToolResult::error(vec![rmcp::model::ContentBlock::text(message.clone())]);
            result.structured_content =
                Some(json!({"error":"Why.","code":code,"retryable":code == "busy"}));
            channel_refusal(tool, &result, &message)
        };
        let taken = refused("device_ports", "port_in_use").unwrap();
        assert_eq!(
            (taken.outcome.as_str(), taken.code),
            ("failed", exit::FAILED)
        );
        assert_eq!(taken.text.as_deref(), Some("Why. (port_in_use)"));
        let problem = taken.problem.unwrap();
        assert_eq!(
            (&problem["code"], &problem["retryable"]),
            (&json!("port_in_use"), &json!(false))
        );
        // The hub's `not_found` is a refusal. Here it is a file that is not among the kept ones.
        let missing = refused("device_files", "not_found").unwrap();
        assert_eq!(missing.code, exit::FAILED);
        assert_eq!(
            refused("device_files", "busy").unwrap().problem.unwrap()["retryable"],
            true
        );
        assert_eq!(
            refused("device_files", "declined").unwrap().code,
            exit::DECLINED
        );
        assert_eq!(
            refused("device_files", "needs_approval").unwrap().code,
            exit::NOBODY_HERE
        );
        assert_eq!(
            refused("device_adb", "not_allowed").unwrap().code,
            exit::FAILED
        );
        assert_eq!(
            refused(RUN_IN_GUEST, "needs_approval").unwrap().code,
            exit::NOBODY_HERE
        );
        // Another tool's text is never read as a code of the channel.
        assert!(refused("tap", "declined").is_none());
    }

    #[test]
    fn a_shell_call_carries_words_and_bytes_unchanged() {
        let words = ["sh".to_owned(), "-c".into(), "cat | wc -c".into()];
        let input: Vec<u8> = (0..=255).collect();
        let command = shell_command(shell_arguments(&words, &input, 90)).unwrap();
        assert_eq!(command.words, words);
        assert_eq!((command.input, command.seconds), (input, 90));
        assert!(shell_command(Map::new()).is_none());
        // The largest input still fits in one call.
        let largest = vec![0; tether_hub_link::lease::commands::MAX_INPUT_BYTES as usize];
        let call = Call {
            version: VERSION.into(),
            tool: RUN_IN_GUEST.into(),
            arguments: shell_arguments(&words, &largest, 600),
        };
        super::super::wire::write_frame(&mut std::io::sink(), &call, MAX_CALL).unwrap();
    }

    #[test]
    fn a_reused_process_number_does_not_count_as_the_bound_process() {
        let me = std::process::id();
        let started = process_start(me).expect("start time of this process");
        assert!(process_alive(me, started));
        assert!(!process_alive(me, started + 1));
        assert!(!process_alive(0, started));
        // Linux: a name may hold parentheses and spaces, and an uncollected process has exited.
        let stat = |state: &str| {
            format!("42 (a) b) {state} 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654 0")
        };
        assert_eq!(stat_start(&stat("S")), Some(987_654));
        assert_eq!(stat_start(&stat("Z")), None);
    }

    #[test]
    fn a_hold_ended_by_the_idle_limit_is_not_called_a_takeover() {
        let usual = tether_hub_link::agent::IDLE;
        assert!(hold_ended("ended", usual, usual).starts_with("No action came for 5 minutes"));
        assert!(hold_ended("ended", usual / 2, usual).contains("takeover"));
        assert!(hold_ended("revoked", usual, usual).contains("revoked"));
        // A hub's own limit replaces the usual one in both directions.
        let short = Duration::from_secs(90);
        assert!(hold_ended("ended", short, short).starts_with("No action came for 90 seconds"));
        let long = Duration::from_secs(1800);
        assert!(hold_ended("ended", usual, long).contains("takeover"));
    }
}
