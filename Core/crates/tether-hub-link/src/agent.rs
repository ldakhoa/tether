use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;

pub mod build;
pub mod local;
pub mod services;
#[cfg(test)]
mod tests;

pub const MAX_REQUEST: usize = 64 * 1024;
pub const MAX_REPLY: usize = 12 * 1024 * 1024;
pub const IDLE: Duration = Duration::from_secs(300);
/// Exact public refusal from DeviceSessions. Keep other host errors private.
pub const START_STORAGE_FAILURE: &str =
    "The Mac could not record this start. Check Fleet storage before retrying.";
/// The Mac's answer to `install_app` when nobody there could approve the install. The fleet client
/// matches it to say which option or setting on the Mac allows installs.
pub const INSTALL_NEEDS_APPROVAL: &str = "Nobody at the Mac could approve the install.";
/// The Mac's answer to `install_app` when the person there declined it, or the hold ended.
pub const INSTALL_DECLINED: &str = "The Mac denied the install or the hold ended.";
pub const SHARE: &str = "share_live";
pub const FRAME: &str = "watch_frame";
pub const ACTIVITY: &str = "watch_activity";
pub const PREPARE_NETWORK: &str = "prepare_flow_network";
pub const NETWORK_READY: &str = "network-ready";
pub const PREPARE_CAPTURE: &str = "prepare_flow_capture";
pub const CAPTURE_READY: &str = "capture-ready";
pub const VIDEO_START: &str = "start_flow_video";
pub const VIDEO_STOP: &str = "stop_flow_video";
pub const VIDEO_READ: &str = "read_flow_video";
pub const VIDEO_BYTES: u64 = 100 * 1024 * 1024;
pub const VIDEO_CHUNK: u64 = 2 * 1024 * 1024;

pub fn screenshot_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 57
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        && bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        Some("image/png")
    } else if bytes.len() >= 12
        && bytes.starts_with(b"\xff\xd8\xff")
        && bytes.ends_with(b"\xff\xd9")
    {
        Some("image/jpeg")
    } else {
        None
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub tool: String,
    pub arguments: Map<String, Value>,
}

impl Request {
    // Cold CoreSimulator bootstatus alone can take 300s. Bound the entire
    // boot, including startup, while the independent renewal loop runs.
    fn operation_limit(&self) -> Duration {
        Duration::from_secs(if self.tool == "boot_device" { 360 } else { 180 })
    }

    pub fn host_reply_limit(&self) -> Duration {
        self.operation_limit() + Duration::from_secs(15)
    }

    pub fn boot_client_limit(&self) -> Duration {
        self.host_reply_limit() + Duration::from_secs(25)
    }

    pub fn immediate_start(&self) -> bool {
        self.tool == "boot_device"
            && self.arguments.get("admission").and_then(Value::as_str) == Some("immediate")
            && (self.arguments.len() == 1 || self.service_tier().is_some())
    }

    pub fn service_tier(&self) -> Option<services::ServiceTier> {
        if self.tool != "boot_device"
            || self.arguments.len() != 2
            || self.arguments.get("admission")?.as_str()? != "immediate"
        {
            return None;
        }
        services::ServiceTier::parse(self.arguments.get("serviceTier")?).ok()
    }

    pub fn build_id(&self) -> Option<i64> {
        if !matches!(self.tool.as_str(), "install_app" | "launch_app") || self.arguments.len() != 1
        {
            return None;
        }
        self.arguments.get("buildId")?.as_i64().filter(|id| *id > 0)
    }

    pub fn operation(&self) -> Option<(&'static str, Map<String, Value>)> {
        let mut args = self.arguments.clone();
        let (name, fields): (&str, &[&str]) = match self.tool.as_str() {
            "boot_device" if self.immediate_start() => return Some(("boot_device", Map::new())),
            "boot_device" => ("boot_device", &[]),
            "shutdown_device" => ("shutdown_device", &[]),
            "query_ui_tree" if args.is_empty() => {
                args.insert("format".into(), json!("json"));
                args.insert("refs".into(), json!(true));
                return Some(("describe_ui", args));
            }
            "query_ui_tree" if args.len() == 1 && args.get("reach")?.is_array() => {
                return Some(("describe_ui", args));
            }
            "screenshot" => ("screenshot", &["format"]),
            "tap" => {
                let target = &["x", "y", "label", "identifier", "ref"];
                if let Some(hold) = args.remove("holdMs") {
                    if !matches!(hold.as_u64(), Some(1..=60_000))
                        || args.keys().any(|key| !target.contains(&key.as_str()))
                    {
                        return None;
                    }
                    args.insert("duration_ms".into(), hold);
                    return Some(("long_press", args));
                }
                ("tap", target)
            }
            "swipe" => (
                "swipe",
                &["from_x", "from_y", "to_x", "to_y", "duration_ms"],
            ),
            "double_tap" => ("double_tap", &["x", "y", "ref"]),
            "pinch" => ("pinch", &["x", "y", "ref", "scale", "duration_ms"]),
            "scroll" => ("scroll", &["direction", "distance", "stop_before_lift"]),
            "settle" => ("settle", &["timeout_ms", "format"]),
            "go_back" => ("go_back", &[]),
            "rotate" => {
                if let Some(timeout) = args.get("timeout_ms")
                    && !matches!(timeout.as_u64(), Some(1..=600_000))
                {
                    return None;
                }
                ("rotate", &["orientation", "timeout_ms"])
            }
            "fold" if args.len() == 1 && args.get("value")?.is_string() => {
                args.insert("setting".into(), json!("posture"));
                return Some(("set_device_setting", args));
            }
            "hide_keyboard" => ("hide_keyboard", &[]),
            "toggle_keyboard" => ("toggle_keyboard", &[]),
            "press_key" => ("press_key", &["key"]),
            "press_button" => ("press_button", &["button"]),
            "type_text" => {
                args.get("text")?.as_str()?;
                if args.get("clear").is_some_and(|clear| !clear.is_boolean()) {
                    return None;
                }
                ("type_text", &["text", "clear"])
            }
            "clear_app_data" => {
                let app = args.get("bundle_id")?.as_str()?;
                if app.len() > 255
                    || !app.contains('.')
                    || !app.split('.').all(|segment| {
                        segment
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphanumeric)
                            && segment
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
                    })
                {
                    return None;
                }
                ("clear_app_data", &["bundle_id"])
            }
            "launch_app" => {
                let bundle = args.get("bundle_id")?.as_str()?;
                if !(1..=255).contains(&bundle.len())
                    || !bundle.as_bytes()[0].is_ascii_alphanumeric()
                    || !bundle
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                {
                    return None;
                }
                if args
                    .get("arguments")
                    .is_some_and(|value| !value.is_object())
                    || args
                        .get("terminate_running")
                        .is_some_and(|value| !value.is_boolean())
                {
                    return None;
                }
                (
                    "launch_app",
                    &["bundle_id", "arguments", "terminate_running"],
                )
            }
            _ => return None,
        };
        args.keys()
            .all(|key| fields.contains(&key.as_str()))
            .then_some((name, args))
    }

    pub fn disconnect(&self) -> bool {
        self.tool == "disconnect_device" && self.arguments.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Admission {
    #[error("The Mac is over its CPU or memory limit.")]
    Load,
    #[error("Another device has the next turn to start on this Mac.")]
    AnotherStarting,
    #[error("The Mac is critically short of memory.")]
    LowMemory,
    #[error("The Mac has reached its limit for agent devices.")]
    Capacity,
}

/// Definitive pre-grant response from the hub. No request reached the Mac.
pub const RESERVED: &str = "Device already in use.";

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Waiting(Admission),
}

impl From<&'static str> for ClaimError {
    fn from(message: &'static str) -> Self {
        Self::Refused(message.into())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Ready,
    /// Hub only. Every automatic queue ticket vanished before any Mac
    /// dispatch. Never infer this from a timeout, disconnect or error text.
    QueueInvalidated,
    /// Hub only, before dispatch. Reply with one revision-bound alternative or null.
    QueueRefresh,
    /// Hub-only response to an explicit choice among revision-bound targets.
    Selected {
        cold: bool,
        session: String,
        revision: String,
    },
    Waiting {
        reason: Admission,
    },
    WatchEnabled,
    Watching {
        id: String,
        origin: Option<String>,
    },
    Gesture {
        point: [f64; 2],
        end: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pinch_radii: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verified: Option<bool>,
    },
    ReceiveBuild,
    Done {
        text: String,
    },
    Image {
        mime: String,
        data: String,
    },
    FlowVideo {
        bytes: u64,
        limited: bool,
    },
    VideoChunk {
        data: String,
    },
    Failed {
        message: String,
    },
    Released,
}

impl Reply {
    pub fn delivered(verified: Option<bool>) -> Self {
        Self::Done {
            text: match verified {
                Some(true) => json!({"reach":"verified"}).to_string(),
                Some(false) => json!({"reach":"unchecked"}).to_string(),
                None => "Done.".into(),
            },
        }
    }
}

pub async fn send(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
    limit: usize,
) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await?;
    stream.flush().await
}

pub async fn receive<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> io::Result<T> {
    let size = stream.read_u32().await? as usize;
    if size == 0 || size > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

#[async_trait::async_trait]
pub trait DeviceAgent: Send + Sync + 'static {
    async fn claim(&self) -> Result<(), ClaimError>;
    async fn renew(&self) -> bool;
    async fn frame(&self) -> Option<Vec<u8>>;
    /// The last nonempty frame was flushed to the Watch circuit. Called
    /// before the next capture or tool call, never for local video samples.
    fn frame_sent(&self) {}
    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply;
    async fn install(&self, build: &build::Staged, cancel: CancellationToken) -> Reply;
    /// Relinquish only this circuit's owner. This can follow a refused or
    /// interrupted claim. Finish cleanup independently of client lifetime.
    async fn release(&self);
}

struct Lease(Option<Arc<dyn DeviceAgent>>);

impl Lease {
    // Move cleanup to a single independent task before yielding. Losing the
    // circuit can drop the waiter but must never replay the provider call.
    fn release(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let agent = self.0.take()?;
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        Some(runtime.spawn(async move { agent.release().await }))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        drop(self.release());
    }
}

// The provider can keep renewing while a peer stops reading. Bound every
// control write, including its flush, and end the circuit on partial output.
const CONTROL_WRITE: Duration = Duration::from_secs(5);
const REPLY_WRITE: Duration = Duration::from_secs(15);

/// How often a claimed circuit asks its provider whether it still holds the device.
const RENEW_INTERVAL: Duration = Duration::from_secs(3);

/// How long one ownership check may take before the Mac gives the hold up. A denial ends the
/// hold at once; this limit only applies to a provider that has not answered.
///
/// A Mac that compiles while it serves devices can leave a task that its provider has already
/// answered unpolled for several seconds, so a single late answer is not evidence that the
/// provider is gone. A provider that stops answering still ends the circuit within
/// `RENEW_INTERVAL + RENEWAL_LIMIT` of its last answer. Nothing is granted while a check is
/// pending: every device call checks the hold again, and a read's reply waits for its own check.
const RENEWAL_LIMIT: Duration = Duration::from_secs(20);

/// A read's reply waits for an ownership check, but never past this much after the read's own
/// limit, so it still reaches the hub within [`Request::host_reply_limit`].
const READ_FENCE_AFTER_LIMIT: Duration = Duration::from_secs(4);

/// How long a live frame may take to capture, and how long the whole frame may take: the capture
/// and then the check that confirms the hold before the picture leaves the Mac. The hub waits
/// five seconds for a whole frame, and ends the hold when none comes, so the answer leaves with
/// two seconds to spare for a Mac that is slow to run this task again. A frame whose check is
/// only slow is sent empty and the hold stays: the periodic check above decides whether a silent
/// provider has lost it.
const FRAME_CAPTURE_LIMIT: Duration = Duration::from_secs(2);
const FRAME_LIMIT: Duration = Duration::from_secs(3);

/// Stop polling a stalled exchange at its deadline, even if input or output
/// is already buffered. Reject a result from a poll that crossed the deadline.
/// Dropping a dispatched call leaves its outcome unknown.
pub async fn with_deadline<T>(limit: Duration, work: impl Future<Output = T>) -> io::Result<T> {
    provider_until(Instant::now() + limit, work).await
}

async fn provider_until<T>(deadline: Instant, work: impl Future<Output = T>) -> io::Result<T> {
    tokio::pin!(work);
    timeout_at(
        deadline,
        std::future::poll_fn(|cx| {
            if Instant::now() >= deadline {
                return std::task::Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
            }
            let result = work.as_mut().poll(cx);
            if Instant::now() >= deadline {
                return std::task::Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
            }
            result.map(Ok)
        }),
    )
    .await?
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionEnd {
    Disconnect,
    RenewalDenied,
    RenewalTimeout,
    PeerDuringCall,
    PeerDuringFrame,
    Idle,
    ReadDenied,
    FrameUnverified,
    SessionTimeout,
    SessionIo,
}

pub(crate) async fn serve(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    agent: Arc<dyn DeviceAgent>,
    library_transfers: bool,
) {
    // Schedule cleanup before any debug trace output, including on cancellation.
    let mut trace;
    let mut lease = Lease(Some(agent.clone()));
    // The hub waits for Ready before sending any request. A closed
    // circuit or premature input must cancel provider preparation too.
    let claim = tokio::select! {
        biased;
        _ = stream.read_u8() => return,
        result = with_deadline(Duration::from_secs(10), agent.claim()) => result,
    };
    match claim {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            let reply = match error {
                ClaimError::Refused(message) => Reply::Failed { message },
                ClaimError::Waiting(reason) => Reply::Waiting { reason },
            };
            let _ = timeout(CONTROL_WRITE, send(&mut stream, &reply, MAX_REPLY)).await;
            return;
        }
        Err(_) => return,
    }
    trace = local::LeaseTrace::new();
    let end = run_claimed(&mut stream, agent.as_ref(), library_transfers, &mut trace).await;
    trace.end = Some(end);
    // Stop renewal first. A provider may revoke access immediately and
    // still need time to close its streams. Never confirm a timed-out release.
    if end == SessionEnd::Disconnect
        && let Some(task) = lease.release()
        && matches!(
            with_deadline(Duration::from_secs(5), task).await,
            Ok(Ok(()))
        )
    {
        let _ = timeout(
            CONTROL_WRITE,
            send(&mut stream, &Reply::Released, MAX_REPLY),
        )
        .await;
    }
}

async fn run_claimed(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    agent: &dyn DeviceAgent,
    library_transfers: bool,
    trace: &mut local::LeaseTrace,
) -> SessionEnd {
    let refresh = async {
        loop {
            tokio::time::sleep(RENEW_INTERVAL).await;
            match trace.renew(RENEWAL_LIMIT, agent.renew()).await {
                Ok(true) => {}
                Ok(false) => return SessionEnd::RenewalDenied,
                Err(_) => return SessionEnd::RenewalTimeout,
            }
        }
    };
    let session = async {
        timeout(CONTROL_WRITE, send(stream, &Reply::Ready, MAX_REPLY)).await??;
        let mut sharing = false;
        let mut idle = Instant::now() + IDLE;
        loop {
            let request: Request = timeout_at(idle, receive(stream, MAX_REQUEST)).await??;
            let timer = local::ProofTimer::start(&request.tool);
            // timeout_at polls a ready request before its timer. A buffered
            // command must not restart the idle budget at the boundary.
            if Instant::now() >= idle {
                return Ok(SessionEnd::Idle);
            }
            if request.tool == SHARE && request.arguments.is_empty() && !sharing {
                sharing = true;
                timeout_at(
                    idle.min(Instant::now() + CONTROL_WRITE),
                    send(stream, &Reply::WatchEnabled, MAX_REPLY),
                )
                .await??;
                continue;
            }
            if request.tool == FRAME && request.arguments.is_empty() && sharing {
                let frame_by = Instant::now() + FRAME_LIMIT;
                let capture = async {
                    let data = with_deadline(FRAME_CAPTURE_LIMIT, agent.frame())
                        .await
                        .ok()
                        .flatten();
                    // Only a refusal ends the hold. A check that has not answered in
                    // time withholds this picture; the next frame asks again.
                    match provider_until(frame_by, agent.renew()).await {
                        Ok(true) => Some(data),
                        Ok(false) => None,
                        Err(_) => Some(None),
                    }
                };
                let Some(data) = (tokio::select! {
                    biased;
                    _ = stream.read_u8() => return Ok(SessionEnd::PeerDuringFrame),
                    result = provider_until(idle, capture) => result?,
                }) else {
                    return Ok(SessionEnd::FrameUnverified);
                };
                let png = data
                    .filter(|bytes| crate::watch::valid_frame(bytes))
                    .unwrap_or_default();
                provider_until(idle.min(Instant::now() + REPLY_WRITE), async {
                    stream.write_u32(png.len() as u32).await?;
                    stream.write_all(&png).await?;
                    stream.flush().await
                })
                .await??;
                if !png.is_empty() {
                    agent.frame_sent();
                }
                continue;
            }
            if matches!(request.tool.as_str(), FRAME | SHARE | ACTIVITY) {
                let failed = Reply::Failed {
                    message: "Invalid watch request.".into(),
                };
                timeout_at(
                    idle.min(Instant::now() + CONTROL_WRITE),
                    send(stream, &failed, MAX_REQUEST),
                )
                .await??;
                continue;
            }
            if request.disconnect() {
                return Ok::<_, io::Error>(SessionEnd::Disconnect);
            }
            let cancel = CancellationToken::new();
            let _guard = cancel.clone().drop_guard();
            let staged = if library_transfers
                && request.tool == "install_app"
                && let Some(id) = request.build_id()
            {
                Some(with_deadline(Duration::from_secs(120), build::stage(stream, id)).await??)
            } else {
                None
            };
            let reading = matches!(
                request.tool.as_str(),
                "query_ui_tree" | "screenshot" | VIDEO_START | VIDEO_STOP | VIDEO_READ
            );
            let limit = request.operation_limit();
            let fence_by = Instant::now() + limit + READ_FENCE_AFTER_LIMIT;
            let operation = async {
                timer.mark("provider");
                match staged {
                    Some(file) => agent.install(&file, cancel).await,
                    None => agent.call(request, cancel).await,
                }
            };
            let reply = tokio::select! {
                biased;
                _ = stream.read_u8() => return Ok(SessionEnd::PeerDuringCall),
                result = with_deadline(limit, operation) => result?,
            };
            timer.mark("completed");
            // Send what was read only once the hold is confirmed. A slow answer
            // delays the reply; only a denial or a provider that never answers
            // ends the hold.
            let fence = (Instant::now() + RENEWAL_LIMIT).min(fence_by);
            if reading {
                // The hub closing the relay ends the hold here too, without waiting for the check.
                let held = tokio::select! {
                    biased;
                    _ = stream.read_u8() => return Ok(SessionEnd::PeerDuringCall),
                    result = provider_until(fence, agent.renew()) => result?,
                };
                if !held {
                    return Ok(SessionEnd::ReadDenied);
                }
            }
            timeout(REPLY_WRITE, send(stream, &reply, MAX_REPLY)).await??;
            timer.mark("replied");
            idle = Instant::now() + IDLE;
        }
    };
    tokio::select! {
        // A failed renewal fences even input already waiting in the stream.
        biased;
        end = refresh => end,
        result = session => match result {
            Ok(end) => end,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => SessionEnd::SessionTimeout,
            Err(_) => SessionEnd::SessionIo,
        },
    }
}
