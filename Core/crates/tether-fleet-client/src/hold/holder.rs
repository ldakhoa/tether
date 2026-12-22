//! The holder: a small background process that owns one attachment to a Fleet booking and answers
//! `tether-fleet device` commands over a private socket.
//!
//! It acts only through [`Devices`], the code behind Fleet MCP's device tools, so the allow-list,
//! checks, limits and refusals are the same. It never repeats an action whose outcome is unknown and
//! never connects again: when the connection is lost the hold ends for good.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tether_hub_link::agent::DEVICE_STOPPED;
use tether_hub_link::refusal::{Code, Refusal};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;

use super::store::{LastAction, Record, Store, now};
use super::wire::{Answer, Call, Image, MAX_ANSWER, MAX_CALL};
use super::{VERSION, exit};
use crate::fleet_mcp::devices::Devices;
use crate::http_client::HttpClient;
use crate::problem::Problem;
use crate::spec::FleetDeviceAccess;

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
    pub session_id: String,
    pub revision: String,
    /// None for a lab phone, which is claimed directly: the hub books virtual devices only.
    pub booking_id: Option<String>,
    pub existing_booking: bool,
    pub run_id: Option<String>,
    /// Sent once, with the claim, and kept nowhere else.
    #[serde(default)]
    pub metadata: serde_json::Map<String, Value>,
    /// None leaves the length to the hub's `lease-default`. Always set for a lab phone, whose
    /// time only the holder counts.
    pub lease_seconds: Option<u64>,
    /// The length to ask for when `lease_seconds` is None and the hub has no default either.
    pub usual_lease_seconds: u64,
    pub max_lease_seconds: Option<u64>,
    pub wait_seconds: u64,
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
    pub device: Option<String>,
    pub platform: Option<String>,
    pub host: Option<String>,
    /// What the machine runs, when it is not a Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_system: Option<String>,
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
    pub screenshots: bool,
    pub installs: bool,
    pub clear_state: bool,
    pub recordings: bool,
    pub share_live: bool,
    pub live_grid: bool,
    pub share_verified_flows: bool,
}

impl Permissions {
    pub fn names(&self) -> Vec<String> {
        [
            (self.screenshots, "allow-screenshots"),
            (self.installs, "allow-installs"),
            (self.clear_state, "allow-clear-state"),
            (self.recordings, "allow-recordings"),
            (self.files.is_some(), "allow-files"),
            (self.ports, "allow-ports"),
            (self.share_live, "share-live"),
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
            physical,
            recordings: self.recordings,
            // The command reads a flow file itself and sends its text.
            flow_files: false,
            save_flows: false,
            clear_state: self.clear_state,
            installs: self.installs,
            share_live: self.share_live,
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

fn log(event: &str) {
    let line = format!("{} {event}\n", now());
    let total = LOGGED.fetch_add(line.len() as u64, Ordering::Relaxed) + line.len() as u64;
    if total <= MAX_LOG {
        let _ = std::io::stderr().write_all(line.as_bytes());
    } else if total - (line.len() as u64) <= MAX_LOG {
        let _ = std::io::stderr().write_all(b"log limit reached\n");
    }
}

/// The one line `connect` waits for, then standard output goes to /dev/null so that a closed
/// terminal cannot stop the holder.
struct Ready {
    sent: bool,
}

impl Ready {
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
struct Hub {
    jobs: std::sync::mpsc::Sender<Job>,
}

impl Hub {
    fn start(origin: &str, token: &str, physical: bool) -> Result<Self, String> {
        let mut client = HttpClient::hub(origin, "--hub", Some(token))?;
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

    async fn booking(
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

/// Why a booking that is not attached any more ended, in a sentence.
pub(super) fn booking_ended(status: &str) -> String {
    match status {
        "expired" => "The booking expired: it was not admitted or attached in time, or reached its time limit.".into(),
        "busy" => "The device is busy. Pass --wait SECONDS to queue for it.".into(),
        "unavailable" => "The Mac or the device became unavailable.".into(),
        "cancelled" | "cancelling" => "The booking was cancelled.".into(),
        "revoked" => "The hub revoked this token's access.".into(),
        "ended" => "The hub ended the connection: a takeover, a hub restart, a lost connection or too long without an action.".into(),
        "unconfirmed" => "The Mac did not confirm the hold.".into(),
        "interrupted" => "The hub interrupted the booking.".into(),
        _ => "The booking ended.".into(),
    }
}

/// Why a booking ended without the device, in a sentence. When the device itself was free, it
/// names the limit that stood in the way.
fn not_reserved(status: &str, code: Code) -> String {
    match code {
        _ if status != "busy" => booking_ended(status),
        Code::HostPressure
        | Code::LoadUnknown
        | Code::AgentDrain
        | Code::IosLimit
        | Code::AndroidLimit
        | Code::RunningLimit
        | Code::AgentLimit
        | Code::MemoryBudget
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
fn ended_code(receipt: &Value) -> Code {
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

    /// One device action, with the same rules and wording as the MCP tool.
    async fn act(&self, tool: &str, arguments: Map<String, Value>) -> Answer {
        if tool == "disconnect" {
            return self.disconnect().await;
        }
        if !self.devices.tools.iter().any(|known| known.name == tool) {
            return refused(Code::Usage, missing_permission(tool));
        }
        let Ok(_running) = self.action.try_lock() else {
            return refused(
                Code::SessionBusy,
                "Another command is still running. Try again when it finishes, or run device disconnect to stop it.",
            );
        };
        if self.cancel.is_cancelled() {
            return refused(Code::HoldEnded, "This device session is ending.");
        }
        // `device status` shows the action while it runs, also after its command was stopped.
        let mut previous = None;
        self.update(|record| {
            previous = record.last_action.replace(LastAction {
                action: command(tool),
                outcome: "running".into(),
                at: now(),
            });
        });
        let result = self
            .devices
            .call(tool, self.arguments(arguments), &self.cancel)
            .await;
        if self.disconnecting.load(Ordering::SeqCst) {
            return unknown(format!(
                "device disconnect stopped {} while it ran, so its outcome is unknown. Connect again and check the device before repeating it.",
                command(tool)
            ));
        }
        let result = match result {
            Err(error) => {
                // Nothing was sent, so the action before this one is still the last.
                self.update(|record| record.last_action = previous);
                return refused(Code::Usage, translate(&error.message));
            }
            Ok(result) => result,
        };
        let (text, error) = content(&result);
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
        if !self.connected().await {
            self.end(format!(
                "The connection to the device ended during {}. Its outcome is unknown.",
                command(tool)
            ));
            return unknown(format!(
                "The connection to the device ended during {}, so its outcome is unknown. The hold has ended: connect again and check the device before repeating it.",
                command(tool)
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
        Answer {
            outcome: "done".into(),
            code: exit::OK,
            text,
            image: image(&result),
            problem: None,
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

/// The reason a device tool's error names.
fn reason(result: &rmcp::model::CallToolResult) -> Option<Refusal> {
    let value = result.structured_content.as_ref()?;
    Some(Refusal::read(0, value.to_string().as_bytes())).filter(|refusal| refusal.named)
}

/// A failed answer of the lease channel. Its words are the channel's own: one that the hub uses
/// too says something else here, so the exit status does not come from the word.
fn channel_refusal(
    tool: &str,
    result: &rmcp::model::CallToolResult,
    message: &str,
) -> Option<Answer> {
    use tether_hub_link::lease::Code;
    if !matches!(tool, "device_files" | "device_ports") {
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
fn content(result: &rmcp::model::CallToolResult) -> (Option<String>, bool) {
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

fn image(result: &rmcp::model::CallToolResult) -> Option<Image> {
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
        "launch_app" => "launch",
        "terminate_app" => "terminate",
        "open_url" => "open",
        "restart_with_build" => "restart",
        "run_flow" => "flow",
        "start_recording" => "record start",
        "stop_recording" => "record stop",
        "device_files" => "files",
        "device_ports" => "ports",
        "disconnect_device" | "disconnect" => "disconnect",
        other => other,
    };
    format!("device {word}")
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

fn missing_permission(tool: &str) -> String {
    let flag = match tool {
        "screenshot" => "--allow-screenshots",
        "install_app" => "--allow-installs",
        "start_recording" | "stop_recording" => "--allow-recordings",
        "restart_with_build" => "--allow-installs and --allow-clear-state",
        "device_files" => "--allow-files FOLDER",
        "device_ports" => "--allow-ports",
        _ => return "Check the command's arguments.".into(),
    };
    format!(
        "This session was connected without {flag}. Permissions are fixed when connecting: disconnect, then connect again with {flag} to use {}.",
        command(tool)
    )
}

async fn hold(
    config: Config,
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
        since: now(),
        session_id: Some(config.session_id.clone()),
        revision: Some(config.revision.clone()),
        booking_id: config.booking_id.clone(),
        run_id: config.run_id.clone(),
        device: config.device.clone(),
        platform: config.platform.clone(),
        host: config.host.clone(),
        host_system: config.host_system.clone(),
        keep: config.keep,
        idle_seconds: config.idle_seconds,
        idle_limit_seconds: config.idle_limit_seconds,
        physical: config.booking_id.is_none(),
        bound_pid: config.bind_pid.map(|(pid, _)| pid),
        permissions: config.permissions.names(),
        ..Record::default()
    };
    let _ = store.write(&record);
    log("connecting");
    let hub = match Hub::start(&config.origin, &token, config.booking_id.is_none()) {
        Ok(hub) => hub,
        Err(message) => return give_up(&store, &mut record, &mut ready, message.into()),
    };
    let Some(devices) = Devices::new(
        &config.origin,
        &token,
        config.permissions.screenshots,
        config.permissions.access(config.booking_id.is_none()),
    ) else {
        return give_up(
            &store,
            &mut record,
            &mut ready,
            "Invalid hub origin or TLS configuration.".into(),
        );
    };
    drop(token);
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
    let connected = tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Problem::new(Code::HoldEnded, "Stopped by a signal before the device was held.")),
        _ = parent_gone => Err(Problem::new(Code::HoldEnded, "The connect command was interrupted.")),
        result = connect(&config, &hub, &devices, &cancel) => result,
    };
    let receipt = match connected {
        Ok(receipt) => receipt,
        Err(problem) => {
            cancel.cancel();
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
            if let Some(booking) = &config.booking_id {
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

/// Books the device, or reads the booking made before, and waits until it is reserved. The flag
/// says that the hub had no use for the metadata.
async fn reserve(config: &Config, id: &str, hub: &Hub) -> Result<(Value, bool), Problem> {
    let mut receipt = if config.existing_booking {
        hub.booking("status", id, Value::Null).await?
    } else {
        let mut selection = json!({"sessionId":config.session_id,"revision":config.revision,
            "waitSeconds":config.wait_seconds});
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
    let deadline = Instant::now() + Duration::from_secs(config.wait_seconds + 30);
    loop {
        match receipt["status"].as_str() {
            Some("reserved") => return Ok((receipt, ignored)),
            Some("pending") if Instant::now() < deadline => {
                log("queued");
                receipt = hub.booking("status", id, json!({"waitSeconds":5})).await?;
            }
            Some("pending") => {
                return Err(Problem::new(
                    Code::QueueExpired,
                    "The device was not free in time.",
                ));
            }
            Some("attached" | "attaching") => {
                return Err(Problem::new(
                    Code::AlreadyAttached,
                    "This booking is already attached, and a booking attaches only once. Make a new booking.",
                ));
            }
            Some(status) => {
                let code = ended_code(&receipt);
                let message = operator_ended(&receipt)
                    .unwrap_or_else(|| config.says(not_reserved(status, code)));
                return Err(Problem::new(code, message));
            }
            None => {
                return Err(Problem::new(
                    Code::ConnectionLost,
                    "Invalid booking receipt.",
                ));
            }
        }
    }
}

async fn connect(
    config: &Config,
    hub: &Hub,
    devices: &Devices,
    cancel: &CancellationToken,
) -> Result<Connected, Problem> {
    let mut attach = json!({"sessionId":config.session_id,"revision":config.revision});
    let (receipt, ignored) = match &config.booking_id {
        Some(id) => {
            attach["bookingId"] = json!(id);
            reserve(config, id, hub).await?
        }
        None => {
            if config.wait_seconds > 0 {
                attach["waitSeconds"] = json!(config.wait_seconds);
            }
            if !config.metadata.is_empty() {
                attach["metadata"] = json!(config.metadata);
            }
            (Value::Null, false)
        }
    };
    log("attaching");
    if let Some(typing) = &config.typing {
        attach["typing"] = json!(typing);
    }
    let result = devices
        .call(
            "connect_device",
            attach.as_object().unwrap().clone(),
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
    if config.boot {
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
                if holder.lease_left().0 <= -LIMIT_GRACE {
                    holder.end(match holder.config.booking_id {
                        Some(_) => "The booking reached its time limit.",
                        None => "The hold reached its time limit (--lease-seconds).",
                    });
                }
                // Idle time does not run while an action does.
                if holder.action.try_lock().is_err() {
                    *holder.last_command.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                } else if let Some(idle) = holder.config.idle_seconds {
                    let last = *holder.last_command.lock().unwrap_or_else(|e| e.into_inner());
                    if last.elapsed() >= Duration::from_secs(idle) {
                        holder.end(format!("No command came for {idle} seconds (--idle)."));
                    }
                }
                if let Some((pid, started)) = holder.config.bind_pid
                    && !process_alive(pid, started)
                {
                    holder.end(format!("Process {pid} exited (--bind-pid)."));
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
        if left > (step / 2) as i64 {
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
            refused(Code::HoldEnded, "This device session is ending.")
        }
    } else {
        *holder
            .last_command
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let reply = holder.act(&call.tool, call.arguments).await;
        let action = if call.tool == "disconnect" {
            "disconnect".to_owned()
        } else {
            call.tool.clone()
        };
        log(&format!("{} {}", command(&action), reply.outcome));
        // A refusal changed nothing on the device and must not hide the action that runs.
        if reply.outcome != "refused" {
            holder.update(|record| {
                record.last_action = Some(LastAction {
                    action: command(&action),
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
    fn messages_name_commands_and_permissions_instead_of_mcp_tools() {
        assert_eq!(
            translate("Call connect_device for this sessionId first."),
            "Call device connect for this session first."
        );
        assert!(missing_permission("screenshot").contains("--allow-screenshots"));
        assert!(missing_permission("install_app").contains("device install"));
        assert!(missing_permission("restart_with_build").contains("--allow-clear-state"));
        assert!(missing_permission("device_files").contains("--allow-files FOLDER"));
        assert!(missing_permission("device_ports").contains("--allow-ports"));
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
    fn a_refusal_of_the_channel_keeps_its_code_and_does_not_borrow_the_hubs_meaning() {
        let refused = |tool: &str, code: &str| {
            let message = json!({"code":code,"message":"Why."}).to_string();
            let mut result =
                rmcp::model::CallToolResult::error(vec![rmcp::model::ContentBlock::text(
                    message.clone(),
                )]);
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
        // Another tool's text is never read as a code of the channel.
        assert!(refused("tap", "declined").is_none());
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
