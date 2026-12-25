//! The `network_*` tools: start and stop recording a device's HTTP and HTTPS traffic, and read
//! what was recorded.
//!
//! Captured traffic is shown as recorded, Authorization headers and cookies included. Nothing
//! is redacted; the descriptions of the tools that show it say so.
//!
//! A request id belongs to the device whose capture recorded it: `network_request` looks the id
//! up among the resolved device's own requests, so one agent cannot read another device's
//! traffic by guessing ids on the wrong device.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde_json::{Map, Value, json};

use super::args::{Args, expand_tilde};
use super::catalog::Tool;
use super::exec::unused_name;
use super::left_running::NETWORK_CAPTURE;
use super::{Content, ToolFailure, ToolHost, ToolOutput};
use crate::device::current_cancellation;
use crate::device_holds::{LeftRunning, WorkChange, WorkPermit};
use crate::model::{DeviceDescriptor, DevicePlatform};
use crate::network::*;

/// The largest body one call shows.
pub const MAX_BODY_BYTES: usize = 262_144;
pub const DEFAULT_BODY_BYTES: usize = 16_384;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
/// URLs in the list are cut here; `network_request` shows them whole.
const URL_LIST_LIMIT: usize = 300;

/// Which requests `network_requests` shows. Every given filter must match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestFilter {
    /// Lowercased, matched against the lowercased URL.
    pub url_contains: Option<String>,
    /// Uppercased.
    pub method: Option<String>,
    pub status: Option<StatusFilter>,
    /// Only requests with a greater id.
    pub after_id: Option<u64>,
    /// Only requests with a smaller id, to page back through a long list.
    pub before_id: Option<u64>,
    /// Only requests that started, got their response headers or ended after this time, to
    /// follow a capture without reading everything again.
    pub changed_after: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    /// An exact code such as 404.
    Exact(u16),
    /// A class such as "4xx", as its first digit.
    Class(u16),
    /// Failed, or a status of 400 and above.
    Error,
}

impl RequestFilter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn matches(&self, request: &NetworkRequest) -> bool {
        if self.after_id.is_some_and(|after| request.id <= after) {
            return false;
        }
        if self.before_id.is_some_and(|before| request.id >= before) {
            return false;
        }
        if let Some(time) = self.changed_after
            && ![
                Some(request.started_at),
                request.responded_at,
                request.finished_at,
            ]
            .into_iter()
            .flatten()
            .any(|changed| changed > time)
        {
            return false;
        }
        if let Some(needle) = &self.url_contains
            && !request.url.to_lowercase().contains(needle)
        {
            return false;
        }
        if let Some(method) = &self.method
            && !request.method.eq_ignore_ascii_case(method)
        {
            return false;
        }
        match self.status {
            None => true,
            Some(StatusFilter::Exact(code)) => request.status == Some(code),
            Some(StatusFilter::Class(class)) => request.status.is_some_and(|s| s / 100 == class),
            Some(StatusFilter::Error) => request.is_error(),
        }
    }
}

/// Which bodies `network_request` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodySelection {
    None,
    Request,
    Response,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkCall {
    Start,
    Stop,
    Status {
        json: bool,
    },
    Requests {
        filter: RequestFilter,
        limit: usize,
        json: bool,
    },
    Request {
        id: u64,
        bodies: BodySelection,
        max_body_bytes: usize,
        curl: bool,
        json: bool,
    },
    Clear,
    ExportHar {
        path: Option<PathBuf>,
    },
    /// Apply network conditions, or lift them with `None`.
    SetConditions {
        conditions: Option<NetworkConditions>,
    },
}

// MARK: Catalog entries

impl Tool {
    /// The network capture tools, offered only when the host can record traffic.
    pub fn is_network(self) -> bool {
        matches!(
            self,
            Self::NetworkStart
                | Self::NetworkStop
                | Self::NetworkStatus
                | Self::NetworkRequests
                | Self::NetworkRequest
                | Self::NetworkClear
                | Self::NetworkExportHar
                | Self::NetworkSetConditions
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::NetworkStart => "network_start",
        Tool::NetworkStop => "network_stop",
        Tool::NetworkStatus => "network_status",
        Tool::NetworkRequests => "network_requests",
        Tool::NetworkRequest => "network_request",
        Tool::NetworkClear => "network_clear",
        Tool::NetworkExportHar => "network_export_har",
        Tool::NetworkSetConditions => "network_set_conditions",
        other => unreachable!("{other:?} is not a network tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::NetworkStart => "Start network capture",
        Tool::NetworkStop => "Stop network capture",
        Tool::NetworkStatus => "Network capture status",
        Tool::NetworkRequests => "List network requests",
        Tool::NetworkRequest => "Read network request",
        Tool::NetworkClear => "Clear network requests",
        Tool::NetworkExportHar => "Export network requests as HAR",
        Tool::NetworkSetConditions => "Set network conditions",
        other => unreachable!("{other:?} is not a network tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::NetworkStart => {
            "Start recording the device's HTTP and HTTPS traffic through a proxy on this Mac, after the user approves; simulators and Android emulators are routed automatically (an emulator's HTTPS is read when Tether can trust its certificate in the system store, otherwise a person installs it), phones need a person to set the Wi-Fi proxy and trust a certificate (network_status says what is missing). Recorded traffic is shown as the app sent it and can contain credentials, such as Authorization headers, cookies and tokens."
        }
        Tool::NetworkStop => {
            "Stop recording the device's traffic and take a simulator or Android emulator off the proxy; the requests already recorded are kept until network_clear. Retry network_stop if network_status reports a pending proxy reset."
        }
        Tool::NetworkStatus => {
            "Report whether network capture is on for the device, how many requests are recorded, which network conditions (slow network, offline) are applied, and what is still needed before traffic shows up, including the steps a person must do on a phone or, when Tether cannot trust its certificate there, on an Android emulator."
        }
        Tool::NetworkRequests => {
            "List the requests recorded for the device, oldest first, one line each with id, method, status, URL, response type, size and duration; filter by URL text, method or status, pass after_id to see only requests made since the last look, or changed_after with the now of an earlier JSON reply to also see requests that have finished since."
        }
        Tool::NetworkRequest => {
            "Read one recorded request by id: timings, headers and the request and response bodies (as text when they are text), and optionally a cURL command that repeats it. Shown as recorded, so it can contain credentials the app sent, such as Authorization headers, cookies and tokens."
        }
        Tool::NetworkClear => {
            "Forget every request recorded for the device; capture keeps running."
        }
        Tool::NetworkExportHar => {
            "Write the device's recorded requests to a HAR 1.2 file on this Mac (~/Downloads by default) and return its path; use it when the user wants the capture kept or opened in another tool. The file holds everything as recorded, credentials included."
        }
        Tool::NetworkSetConditions => {
            "Simulate a slow, unreliable or missing network for the device while capture is on (network_start first): pick a preset (wifi, lte, 3g, edge, very-bad, offline), or set latency_ms, download_kbps, upload_kbps and failure_percent yourself, optionally only for some hosts; preset \"off\" lifts them. Use it to test loading states, timeouts, retries and offline handling. Only traffic through Tether's proxy is affected: on a simulator, apps that follow the system proxy (or newly launched apps using URLSession on the fallback route); on an Android emulator, apps that follow Android's proxy setting; on a phone, traffic sent through the Wi-Fi proxy. Other traffic and anything that is not HTTP or HTTPS are untouched. Latency is added once per request and once per new HTTPS connection, bandwidth is shared by all the device's connections, failures reset the connection, and offline resets new connections and closes open ones. Requests slowed or failed this way are marked in network_requests. Conditions end when capture stops."
        }
        other => unreachable!("{other:?} is not a network tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        text_property(
            "Device id or name from list_devices. Optional when exactly one device is booted.",
        ),
    );
    let mut required: Vec<&str> = Vec::new();
    let mut add = |key: &str, value: Value| {
        properties.insert(key.into(), value);
    };
    match tool {
        Tool::NetworkRequests => {
            add(
                "url_contains",
                text_property("Only requests whose URL contains this text, ignoring case."),
            );
            add(
                "method",
                text_property("Only requests with this HTTP method, ignoring case, e.g. \"POST\"."),
            );
            add(
                "status",
                text_property(
                    "Only responses with this status: a code such as \"404\", a class such as \"4xx\", or \"error\" for failed requests and statuses of 400 and above.",
                ),
            );
            add(
                "after_id",
                json!({"type": "integer", "description": "Only requests with an id greater than this, to see what happened since a previous call."}),
            );
            add(
                "before_id",
                json!({"type": "integer", "description": "Only requests with an id smaller than this, to page back through more requests than limit allows."}),
            );
            add(
                "changed_after",
                text_property(
                    "Only requests that started, got their response or ended after this time, an RFC 3339 time such as the \"now\" of an earlier reply with format \"json\"; use it to follow a capture.",
                ),
            );
            add(
                "limit",
                json!({"type": "integer", "description": "At most this many of the newest matching requests, 1 to 200. Default 50."}),
            );
            add("format", format_property());
        }
        Tool::NetworkRequest => {
            required.push("id");
            add(
                "id",
                text_property("Request id from network_requests, such as \"#12\"."),
            );
            add(
                "body",
                json!({"type": "string", "description": "Which bodies to show. Default \"both\".", "enum": ["none", "request", "response", "both"]}),
            );
            add(
                "max_body_bytes",
                json!({"type": "integer", "description": "Show at most this many bytes of each body, 1 to 262144. Default 16384."}),
            );
            add(
                "curl",
                json!({"type": "boolean", "description": "Also return a cURL command that repeats the request. Default false."}),
            );
            add("format", format_property());
        }
        Tool::NetworkStatus => add("format", format_property()),
        Tool::NetworkExportHar => add(
            "path",
            text_property(
                "Absolute path of the file to write, ending in .har; or a folder. Default: a .har named after the device and time in ~/Downloads.",
            ),
        ),
        Tool::NetworkSetConditions => {
            let mut presets: Vec<&str> = vec!["off"];
            presets.extend(NetworkConditionsPreset::ALL.map(|p| p.id()));
            add(
                "preset",
                json!({"type": "string", "enum": presets, "description": "Ready-made conditions: \"wifi\" (no limits), \"lte\" (+50 ms, 20 Mbit/s down, 5 Mbit/s up), \"3g\" (+100 ms, 780 kbit/s down, 330 kbit/s up), \"edge\" (+400 ms, 240 kbit/s down, 200 kbit/s up), \"very-bad\" (+500 ms, 1 Mbit/s each way, 10% of connections fail), \"offline\" (every new connection fails at once). \"off\" lifts all conditions. Values given alongside a preset adjust it; without a preset they are custom conditions starting from no change."}),
            );
            add(
                "latency_ms",
                json!({"type": "integer", "description": "Milliseconds added once per request and once per new HTTPS connection, 0 to 60000."}),
            );
            add(
                "download_kbps",
                json!({"type": "integer", "description": "Download limit for the whole device, in kbit/s (1000 bits per second), 1 to 10000000; 0 for no limit."}),
            );
            add(
                "upload_kbps",
                json!({"type": "integer", "description": "Upload limit for the whole device, in kbit/s, 1 to 10000000; 0 for no limit."}),
            );
            add(
                "failure_percent",
                json!({"type": "integer", "description": "Percent of new requests and connections that fail with a connection error, 0 to 100. Stands in for packet loss, which a proxy cannot cause."}),
            );
            add(
                "offline",
                json!({"type": "boolean", "description": "True to make every new connection fail at once and close open ones."}),
            );
            add(
                "hosts",
                json!({"type": "array", "items": {"type": "string"}, "description": "Only traffic to these hosts is affected; the rest runs normally. \"example.com\" covers it and its subdomains, \"*.example.com\" only its subdomains. Default: every host."}),
            );
        }
        _ => {}
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

fn text_property(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn format_property() -> Value {
    json!({"type": "string", "enum": ["text", "json"], "description": "\"text\" (default) for reading, or \"json\" for a program."})
}

// MARK: Parsing

impl NetworkCall {
    pub fn parse(tool: Tool, args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        Ok(match tool {
            Tool::NetworkStart => Self::Start,
            Tool::NetworkStop => Self::Stop,
            Tool::NetworkStatus => Self::Status { json: json(args)? },
            Tool::NetworkClear => Self::Clear,
            Tool::NetworkRequests => Self::Requests {
                filter: RequestFilter {
                    url_contains: args.non_empty("url_contains")?.map(|u| u.to_lowercase()),
                    method: args.non_empty("method")?.map(|m| m.to_uppercase()),
                    status: status_filter(args)?,
                    after_id: args.int("after_id", 0, i64::MAX)?.map(|id| id as u64),
                    before_id: args.int("before_id", 0, i64::MAX)?.map(|id| id as u64),
                    changed_after: changed_after(args)?,
                },
                limit: args
                    .int("limit", 1, MAX_LIMIT as i64)?
                    .map_or(DEFAULT_LIMIT, |l| l as usize),
                json: json(args)?,
            },
            Tool::NetworkRequest => Self::Request {
                id: request_id(args)?,
                bodies: match args.choice("body", &["none", "request", "response", "both"])? {
                    Some("none") => BodySelection::None,
                    Some("request") => BodySelection::Request,
                    Some("response") => BodySelection::Response,
                    _ => BodySelection::Both,
                },
                max_body_bytes: args
                    .int("max_body_bytes", 1, MAX_BODY_BYTES as i64)?
                    .map_or(DEFAULT_BODY_BYTES, |b| b as usize),
                curl: args.bool("curl")?.unwrap_or(false),
                json: json(args)?,
            },
            Tool::NetworkSetConditions => Self::SetConditions {
                conditions: conditions(args)?,
            },
            Tool::NetworkExportHar => {
                let path = match args.non_empty("path")? {
                    None => None,
                    Some(text) => {
                        let expanded = expand_tilde(&text, home);
                        if !expanded.starts_with('/') {
                            return Err(ToolFailure::Invalid(
                                "network_export_har: \"path\" must be an absolute path on this Mac."
                                    .into(),
                            ));
                        }
                        let path = PathBuf::from(expanded);
                        if let Some(extension) = path.extension().and_then(|e| e.to_str())
                            && !extension.eq_ignore_ascii_case("har")
                        {
                            return Err(ToolFailure::Invalid(
                                "network_export_har: \"path\" must end in .har, or be a folder."
                                    .into(),
                            ));
                        }
                        Some(path)
                    }
                };
                Self::ExportHar { path }
            }
            other => unreachable!("{other:?} is not a network tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Start => "Start network capture".into(),
            Self::Stop => "Stop network capture".into(),
            Self::Status { .. } => "Check network capture".into(),
            Self::Requests { .. } => "List network requests".into(),
            Self::Request { id, .. } => format!("Read network request #{id}"),
            Self::Clear => "Clear network requests".into(),
            Self::ExportHar { .. } => "Export network capture".into(),
            Self::SetConditions { conditions: None } => "Lift network conditions".into(),
            Self::SetConditions {
                conditions: Some(conditions),
            } => format!("Set network conditions: {}", conditions.label),
        }
    }

    /// For starting capture: the question to ask (title, detail) and what is being allowed.
    pub fn approval(&self, client: &str, device: &str) -> Option<(String, String, String)> {
        let Self::Start = self else { return None };
        Some((
            format!("Record the network traffic of {device}?"),
            format!(
                "{client} wants to record the HTTP and HTTPS traffic of the apps on {device} through a proxy on this Mac, and to read all of it, including anything the apps send in confidence such as passwords, tokens and cookies."
            ),
            format!("record the network traffic of {device}"),
        ))
    }
}

/// The conditions `network_set_conditions` asks for; `None` lifts them.
fn conditions(args: &Args) -> Result<Option<NetworkConditions>, ToolFailure> {
    let mut ids: Vec<&str> = vec!["off"];
    ids.extend(NetworkConditionsPreset::ALL.map(|p| p.id()));
    let preset = args.choice("preset", &ids)?;
    let latency = args.int("latency_ms", 0, 60_000)?;
    let down = args.int("download_kbps", 0, 10_000_000)?;
    let up = args.int("upload_kbps", 0, 10_000_000)?;
    let failure = args.int("failure_percent", 0, 100)?;
    let offline = args.bool("offline")?;
    let hosts = match args.value("hosts") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(text)) => text
            .split(',')
            .map(|h| h.trim().to_owned())
            .filter(|h| !h.is_empty())
            .collect(),
        Some(Value::Array(items)) => {
            let mut hosts = Vec::new();
            for item in items {
                let Some(text) = item.as_str() else {
                    return Err(args.invalid(
                        "hosts",
                        "a list of host names such as \"example.com\" or \"*.example.com\"",
                    ));
                };
                if !text.trim().is_empty() {
                    hosts.push(text.trim().to_owned());
                }
            }
            hosts
        }
        Some(_) => {
            return Err(args.invalid(
                "hosts",
                "a list of host names such as \"example.com\" or \"*.example.com\"",
            ));
        }
    };
    let adjusted = latency.is_some()
        || down.is_some()
        || up.is_some()
        || failure.is_some()
        || offline.is_some();
    if preset == Some("off") {
        if adjusted || !hosts.is_empty() {
            return Err(ToolFailure::Invalid(
                "network_set_conditions: \"off\" lifts every condition, so give no other values with it.".into(),
            ));
        }
        return Ok(None);
    }
    let mut conditions = match preset.and_then(NetworkConditionsPreset::from_id) {
        Some(preset) => preset.conditions(),
        None if adjusted => NetworkConditions {
            label: "Custom".into(),
            ..Default::default()
        },
        None => {
            return Err(ToolFailure::Invalid(
                "network_set_conditions: give a preset (or \"off\"), or at least one of latency_ms, download_kbps, upload_kbps, failure_percent and offline.".into(),
            ));
        }
    };
    if preset.is_some() && adjusted {
        conditions.label = format!("{} (adjusted)", conditions.label);
    }
    let limit = |kbps: i64| (kbps > 0).then_some(kbps as u32);
    if let Some(ms) = latency {
        conditions.latency_ms = ms as u32;
    }
    if let Some(kbps) = down {
        conditions.download_kbps = limit(kbps);
    }
    if let Some(kbps) = up {
        conditions.upload_kbps = limit(kbps);
    }
    if let Some(percent) = failure {
        conditions.failure_percent = percent as u8;
    }
    if let Some(offline) = offline {
        conditions.offline = offline;
    }
    conditions.hosts = hosts;
    Ok(Some(conditions))
}

/// True for `"format": "json"`.
fn json(args: &Args) -> Result<bool, ToolFailure> {
    Ok(args.choice("format", &["text", "json"])? == Some("json"))
}

/// An RFC 3339 time, such as the `now` of an earlier JSON reply.
fn changed_after(args: &Args) -> Result<Option<SystemTime>, ToolFailure> {
    let Some(text) = args.non_empty("changed_after")? else {
        return Ok(None);
    };
    DateTime::parse_from_rfc3339(text.trim())
        .map(|time| Some(SystemTime::from(time)))
        .map_err(|_| {
            args.invalid(
                "changed_after",
                "an RFC 3339 time such as \"2026-01-31T09:30:00.000Z\"",
            )
        })
}

/// `#12`, `12` or 12.
fn request_id(args: &Args) -> Result<u64, ToolFailure> {
    let invalid = || args.invalid("id", "a request id from network_requests, such as \"#12\"");
    match args.value("id") {
        None => Err(args.required_error("id")),
        Some(Value::Number(number)) => number.as_u64().ok_or_else(invalid),
        Some(Value::String(text)) => {
            let trimmed = text.trim().trim_start_matches('#');
            if trimmed.is_empty() {
                return Err(args.required_error("id"));
            }
            trimmed.parse().map_err(|_| invalid())
        }
        Some(_) => Err(invalid()),
    }
}

/// "404", "4xx" or "error" (and a bare number 404).
fn status_filter(args: &Args) -> Result<Option<StatusFilter>, ToolFailure> {
    let invalid = || {
        args.invalid(
            "status",
            "a status code such as \"404\", a class such as \"4xx\", or \"error\"",
        )
    };
    let text = match args.value("status") {
        None => return Ok(None),
        Some(Value::String(text)) => text.trim().to_lowercase(),
        Some(Value::Number(number)) => number.as_u64().ok_or_else(invalid)?.to_string(),
        Some(_) => return Err(invalid()),
    };
    if text.is_empty() {
        return Ok(None);
    }
    if text == "error" {
        return Ok(Some(StatusFilter::Error));
    }
    if let Some(class) = text.strip_suffix("xx") {
        return match class.parse::<u16>() {
            Ok(class @ 1..=5) if class.to_string() == class_text(&text) => {
                Ok(Some(StatusFilter::Class(class)))
            }
            _ => Err(invalid()),
        };
    }
    match text.parse::<u16>() {
        Ok(code @ 100..=599) if text.len() == 3 => Ok(Some(StatusFilter::Exact(code))),
        _ => Err(invalid()),
    }
}

fn class_text(text: &str) -> &str {
    &text[..text.len() - 2]
}

// MARK: Formatting

/// "512 B", "1.2 KB", "3.4 MB".
pub fn bytes(count: u64) -> String {
    const KB: f64 = 1024.0;
    match count {
        0..=1023 => format!("{count} B"),
        1024..=1_048_575 => format!("{:.1} KB", count as f64 / KB),
        _ => format!("{:.1} MB", count as f64 / (KB * KB)),
    }
}

/// "134 ms", "1.2 s".
pub fn duration(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.1} s", duration.as_secs_f64())
    }
}

fn utc(time: std::time::SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// What `network_status` and `network_start` say. `android` is true for an Android emulator.
/// `recorded` is how many requests the device has recorded, when known.
pub fn status_text(
    device: &str,
    android: bool,
    status: &NetworkCaptureStatus,
    recorded: Option<usize>,
) -> String {
    let recorded_sentence = |on: bool| match recorded {
        Some(0) if on => "No requests recorded yet.".to_owned(),
        Some(0) => "Nothing is recorded.".to_owned(),
        Some(count) if on => format!("{} recorded.", plural(count, "request", "requests")),
        Some(count) => format!(
            "{} recorded, kept until network_clear.",
            plural(count, "request is", "requests are")
        ),
        None => String::new(),
    };
    if !status.is_capturing {
        let mut parts = vec![format!("Network capture on {device} is off.")];
        parts.push(recorded_sentence(false));
        if status.route_reset_pending {
            parts.push("The device may still use the proxy. Retry network_stop to restore its network settings.".into());
        } else {
            parts.push("Call network_start to begin.".into());
        }
        parts.retain(|part| !part.is_empty());
        return parts.join(" ");
    }
    let proxy = match (&status.proxy_host, status.proxy_port) {
        (Some(host), Some(port)) => format!(": proxy {host}:{port}"),
        _ => String::new(),
    };
    let mut headline = format!("Network capture on {device} is on{proxy}.");
    let recorded_now = recorded_sentence(true);
    if !recorded_now.is_empty() {
        headline.push(' ');
        headline.push_str(&recorded_now);
    }
    let mut lines = vec![headline];
    match status.routing {
        NetworkRouting::Automatic if android => android_lines(status, &mut lines),
        NetworkRouting::Automatic => {
            lines.push(
                "Tether sends this simulator's traffic through the proxy and trusts its certificate itself, so there is nothing to set up on the device.".into(),
            );
            lines.push(
                "The simulator's system proxy also captures Safari and web views. If the runtime blocks that setting, only newly launched apps using URLSession are captured. Relaunch an app if its traffic is missing (launch_app with terminate_running).".into(),
            );
        }
        NetworkRouting::Manual => {
            let host = status.proxy_host.as_deref().unwrap_or("(unknown)");
            let port = status.proxy_port.map_or("?".to_owned(), |p| p.to_string());
            let url = status
                .certificate_download_url
                .as_deref()
                .unwrap_or("(unknown)");
            let trusted = status.certificate_trust == CertificateTrust::Trusted;
            let mut steps = [
                (
                    status.has_seen_traffic,
                    format!(
                        "Set the Wi-Fi HTTP proxy to {host}:{port} (Settings > Wi-Fi > the network's (i) button > Configure Proxy > Manual)."
                    ),
                ),
                (
                    status.has_downloaded_certificate || trusted,
                    format!(
                        "Open {url} in Safari on the device and install the profile it downloads (Settings > General > VPN & Device Management)."
                    ),
                ),
                (
                    trusted,
                    "Turn on full trust for the Tether certificate under Settings > General > About > Certificate Trust Settings.".into(),
                ),
            ];
            if status.certificate_trust == CertificateTrust::Rejected {
                steps[2].1.push_str(
                    " The device is refusing the certificate, so this step is missing or the app pins its own certificate.",
                );
            }
            let pending = steps.iter().filter(|(done, _)| !done).count();
            lines.push(
                if pending == 0 {
                    "This phone is set up by hand and all three steps are done."
                } else {
                    "This phone has to be set up by hand, and you cannot do that yourself: ask the person with the device (request_user) to do the steps marked not done, then check again with network_status."
                }
                .into(),
            );
            for (index, (done, text)) in steps.iter().enumerate() {
                lines.push(format!(
                    "{}. [{}] {text}",
                    index + 1,
                    if *done { "done" } else { "not done" }
                ));
            }
        }
    }
    if let Some(conditions) = &status.conditions {
        lines.push(format!(
            "Network conditions: {}. They slow or fail only traffic through Tether's proxy and end when capture stops.",
            conditions.summary()
        ));
    }
    lines.join("\n")
}

/// How an Android device or emulator is routed, and what is still needed for its HTTPS.
fn android_lines(status: &NetworkCaptureStatus, lines: &mut Vec<String>) {
    lines.push(
        "Tether sends this Android device's traffic through the proxy with Android's global HTTP proxy setting (using adb reverse on physical devices), so apps that follow it are captured from their next connection, apps already running included; apps that ignore it are not captured, and the setting is taken off when capture stops.".into(),
    );
    let trust = status.certificate_trust;
    match &status.certificate_step {
        None => {
            lines.push(
                "Tether trusts its certificate in the emulator's system certificates until the emulator restarts, so HTTPS is read in every app that trusts them; Chrome, web views and most apps do.".into(),
            );
            if trust == CertificateTrust::Rejected {
                lines.push(
                    "The emulator has refused the certificate so far: the app pins its own certificate or trusts only its own, so its HTTPS is recorded only by host.".into(),
                );
            }
        }
        Some(step) => {
            let trusted = trust == CertificateTrust::Trusted;
            lines.push(
                if trusted {
                    "HTTPS is being read: the person installed Tether's certificate."
                } else {
                    "Tether cannot trust its certificate on this emulator's system image, so HTTPS is not read yet, and you cannot fix that yourself: ask the person with the emulator (request_user) to do this step, then check again with network_status."
                }
                .into(),
            );
            lines.push(format!(
                "1. [{}] {step}",
                if trusted { "done" } else { "not done" }
            ));
        }
    }
}

fn cut_url(url: &str) -> String {
    if url.chars().count() > URL_LIST_LIMIT {
        let cut: String = url.chars().take(URL_LIST_LIMIT).collect();
        format!("{cut}…")
    } else {
        url.to_owned()
    }
}

/// The status column: the status code, or the state while there is none.
fn outcome(request: &NetworkRequest) -> String {
    match &request.state {
        NetworkState::Failed(reason) => format!("failed: {reason}"),
        state => match request.status {
            Some(status) => status.to_string(),
            None => match state {
                NetworkState::Pending => "pending".into(),
                NetworkState::Receiving => "receiving".into(),
                _ => "completed".into(),
            },
        },
    }
}

/// One line of `network_requests`.
pub fn request_line(request: &NetworkRequest) -> String {
    if request.kind == NetworkKind::Tunnel {
        let result = match &request.state {
            NetworkState::Pending | NetworkState::Receiving => "open".to_owned(),
            NetworkState::Completed => "passed through unread".to_owned(),
            NetworkState::Failed(reason) => format!("not read: {reason}"),
        };
        let mut line = format!("#{} | tunnel | {} | {result}", request.id, request.host);
        if let Some(conditions) = &request.conditions {
            line.push_str(&format!(" | conditions: {conditions}"));
        }
        return line;
    }
    let method = if request.kind == NetworkKind::WebSocket {
        format!("{} (WebSocket)", request.method)
    } else {
        request.method.clone()
    };
    let size = if request.status.is_some() {
        bytes(request.response_body_size)
    } else {
        "-".into()
    };
    let mut line = format!(
        "#{} | {method} | {} | {} | {} | {size} | {}",
        request.id,
        outcome(request),
        cut_url(&request.url),
        request.response_media_type().as_deref().unwrap_or("-"),
        request.duration().map_or("-".into(), duration)
    );
    if let Some(conditions) = &request.conditions {
        line.push_str(&format!(" | conditions: {conditions}"));
    }
    line
}

/// The lines of `network_requests` for `requests` (oldest first) under `filter`: a count line,
/// then the newest `limit` matches, oldest first.
pub fn request_list(
    device: &str,
    requests: &[NetworkRequest],
    filter: &RequestFilter,
    limit: usize,
) -> String {
    let matching: Vec<&NetworkRequest> = requests.iter().filter(|r| filter.matches(r)).collect();
    let recorded = requests.len();
    if matching.is_empty() {
        return if recorded == 0 {
            format!("No requests are recorded on {device}.")
        } else {
            format!(
                "No requests match ({} recorded on {device}).",
                plural(recorded, "request", "requests")
            )
        };
    }
    let shown = &matching[matching.len().saturating_sub(limit)..];
    let newest = if shown.len() < matching.len() {
        "the newest "
    } else {
        ""
    };
    let header = if filter.is_empty() {
        format!(
            "Showing {newest}{} of {recorded} requests recorded on {device}.",
            shown.len()
        )
    } else {
        format!(
            "Showing {newest}{} of {} matching requests ({recorded} recorded on {device}).",
            shown.len(),
            matching.len()
        )
    };
    let mut lines = vec![header];
    lines.extend(shown.iter().map(|r| request_line(r)));
    lines.join("\n")
}

fn headers_section(label: &str, headers: &[NetworkHeader]) -> String {
    if headers.is_empty() {
        return format!("{label}: none");
    }
    let mut lines = vec![format!("{label} ({}):", headers.len())];
    lines.extend(headers.iter().map(|h| format!("  {}: {}", h.name, h.value)));
    lines.join("\n")
}

/// Media types whose bodies are text.
fn is_textual(media: &str) -> bool {
    media.starts_with("text/")
        || media.ends_with("+json")
        || media.ends_with("+xml")
        || matches!(
            media,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-javascript"
                | "application/ecmascript"
                | "application/x-www-form-urlencoded"
                | "application/graphql"
                | "application/x-ndjson"
                | "application/yaml"
                | "application/x-yaml"
                | "multipart/form-data"
        )
}

/// The bytes as text, or `None` when they are binary. A body whose media type is textual is
/// text even when it is not valid UTF-8 (shown with replacement characters); any other body
/// is text only when it is valid UTF-8 without NUL bytes. `may_be_cut` says the end may have
/// split a character.
fn decode(data: &[u8], textual: bool, may_be_cut: bool) -> Option<String> {
    let strict = match std::str::from_utf8(data) {
        Ok(text) => Some(text),
        Err(error) if may_be_cut && error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    };
    match strict {
        Some(text) if textual || !text.contains('\0') => Some(text.to_owned()),
        Some(_) => None,
        None if textual => Some(String::from_utf8_lossy(data).into_owned()),
        None => None,
    }
}

/// One body for `network_request`. `label` is e.g. "Response body"; `body` is what the host
/// returned for it.
pub fn body_section(
    label: &str,
    body: Option<&NetworkBody>,
    fallback_type: Option<&str>,
    max_bytes: usize,
) -> String {
    let Some(body) = body else {
        return format!("{label}: none.");
    };
    if body.data.is_empty() {
        return format!("{label}: empty.");
    }
    let content_type = body.content_type.as_deref().or(fallback_type);
    let media = content_type.map(media_type);
    let type_name = media.as_deref().unwrap_or("unknown type");
    let total = body.data.len();
    let shown = &body.data[..total.min(max_bytes)];
    let cut_here = shown.len() < total;
    let textual = media.as_deref().is_some_and(is_textual);
    let mut notes = Vec::new();
    if body.is_truncated {
        notes.push(format!(
            "Tether's capture kept only the first {} of this body, which was larger than its capture limit; the rest is not recorded.",
            bytes(total as u64)
        ));
    }
    let Some(text) = decode(shown, textual, cut_here || body.is_truncated) else {
        let mut line = format!(
            "{label}: binary, {}, {type_name}; not shown.",
            bytes(total as u64)
        );
        for note in notes {
            line.push(' ');
            line.push_str(&note);
        }
        return line;
    };
    if cut_here {
        notes.insert(
            0,
            if total > MAX_BODY_BYTES {
                format!(
                    "Showing the first {} of {total} bytes; max_body_bytes allows at most {MAX_BODY_BYTES}.",
                    shown.len()
                )
            } else {
                format!(
                    "Showing the first {} of {total} bytes; pass a larger max_body_bytes to see more.",
                    shown.len()
                )
            },
        );
    }
    let mut out = format!("{label} ({}, {type_name}):\n{text}", bytes(total as u64));
    for note in notes {
        out.push_str(&format!("\n[{note}]"));
    }
    out
}

fn default_har_name(device_name: &str, now: DateTime<Local>) -> String {
    let safe: String = device_name
        .chars()
        .map(|c| if c == '/' || c == ':' { '-' } else { c })
        .collect();
    format!("{safe} network {}.har", now.format("%Y-%m-%d at %H.%M.%S"))
}

// MARK: JSON

// The replies with `"format": "json"`, for a program such as the browser page's Network tab.
// Field names are camelCase; times are RFC 3339 in UTC with milliseconds.

/// URLs in a JSON list are cut here; `network_request` gives them whole.
const URL_JSON_LIST_LIMIT: usize = 2_000;

fn conditions_json(conditions: &NetworkConditions) -> Value {
    json!({
        "label": conditions.label,
        "latencyMs": conditions.latency_ms,
        "downloadKbps": conditions.download_kbps,
        "uploadKbps": conditions.upload_kbps,
        "failurePercent": conditions.failure_percent,
        "offline": conditions.offline,
        "hosts": conditions.hosts,
        "summary": conditions.summary(),
    })
}

/// `network_status` as JSON. `text` is what the text format says, for a person.
pub fn status_json(
    device: &str,
    android: bool,
    status: &NetworkCaptureStatus,
    recorded: usize,
) -> Value {
    json!({
        "capturing": status.is_capturing,
        "routeResetPending": status.route_reset_pending,
        "routing": match status.routing {
            NetworkRouting::Automatic => "automatic",
            NetworkRouting::Manual => "manual",
        },
        "android": android,
        "proxyHost": status.proxy_host,
        "proxyPort": status.proxy_port,
        "certificateUrl": status.certificate_download_url,
        "certificateTrust": match status.certificate_trust {
            CertificateTrust::Unknown => "unknown",
            CertificateTrust::Trusted => "trusted",
            CertificateTrust::Rejected => "rejected",
        },
        "seenTraffic": status.has_seen_traffic,
        "downloadedCertificate": status.has_downloaded_certificate,
        "certificateStep": status.certificate_step,
        "conditions": status.conditions.as_ref().map(conditions_json),
        "presets": NetworkConditionsPreset::ALL
            .iter()
            .map(|preset| json!({"id": preset.id(), "title": preset.title()}))
            .collect::<Vec<_>>(),
        "recorded": recorded,
        "text": status_text(device, android, status, Some(recorded)),
    })
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

/// One request as JSON, without its headers. `url_limit` cuts the URL (`None` keeps it whole).
fn request_json(request: &NetworkRequest, url_limit: Option<usize>) -> Value {
    let url = match url_limit {
        Some(limit) if request.url.chars().count() > limit => {
            let cut: String = request.url.chars().take(limit).collect();
            format!("{cut}…")
        }
        _ => request.url.clone(),
    };
    let (state, error) = match &request.state {
        NetworkState::Pending => ("pending", None),
        NetworkState::Receiving => ("receiving", None),
        NetworkState::Completed => ("completed", None),
        NetworkState::Failed(reason) => ("failed", Some(reason.as_str())),
    };
    json!({
        "id": request.id,
        "kind": match request.kind {
            NetworkKind::Http => "http",
            NetworkKind::WebSocket => "websocket",
            NetworkKind::Tunnel => "tunnel",
        },
        "state": state,
        "error": error,
        "method": request.method,
        "url": url,
        "host": request.host,
        "path": if request.kind == NetworkKind::Tunnel { String::new() } else { request.path_and_query() },
        "status": request.status,
        "httpVersion": request.http_version,
        "mediaType": request.response_media_type(),
        "requestBodySize": request.request_body_size,
        "responseBodySize": request.response_body_size,
        "startedAt": utc(request.started_at),
        "timeToResponseMs": request.time_to_response().map(millis),
        "durationMs": request.duration().map(millis),
        "conditions": request.conditions,
    })
}

/// `network_requests` as JSON: the newest `limit` matches, oldest first. `now` is when the
/// requests were read, to pass back as `changed_after` (less a little, since a request's times
/// are set by another task and may land just before the read).
pub fn request_list_json(
    requests: &[NetworkRequest],
    filter: &RequestFilter,
    limit: usize,
    now: SystemTime,
    status: Option<&NetworkCaptureStatus>,
) -> Value {
    let matching: Vec<&NetworkRequest> = requests.iter().filter(|r| filter.matches(r)).collect();
    let shown = &matching[matching.len().saturating_sub(limit)..];
    json!({
        "now": utc(now),
        "recorded": requests.len(),
        "oldestId": requests.iter().map(|r| r.id).min(),
        "newestId": requests.iter().map(|r| r.id).max(),
        "matching": matching.len(),
        "capturing": status.map(|s| s.is_capturing),
        "routeResetPending": status.map(|s| s.route_reset_pending),
        "requests": shown
            .iter()
            .map(|r| request_json(r, Some(URL_JSON_LIST_LIMIT)))
            .collect::<Vec<_>>(),
    })
}

fn headers_json(headers: &[NetworkHeader]) -> Value {
    Value::Array(
        headers
            .iter()
            .map(|h| json!({"name": h.name, "value": h.value}))
            .collect(),
    )
}

/// The image types a body is attached as an image for, by media type.
fn raster_image(media: &str) -> Option<&'static str> {
    match media {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// One body as JSON, and the body as an image when it is a whole raster image within
/// `max_bytes`. `None` when there is no body.
fn body_json(
    body: Option<&NetworkBody>,
    fallback_type: Option<&str>,
    max_bytes: usize,
) -> (Value, Option<Content>) {
    let Some(body) = body else {
        return (Value::Null, None);
    };
    let content_type = body.content_type.as_deref().or(fallback_type);
    let media = content_type.map(media_type);
    let total = body.data.len();
    let shown = &body.data[..total.min(max_bytes)];
    let cut = shown.len() < total;
    let textual = media.as_deref().is_some_and(is_textual);
    let image = media
        .as_deref()
        .and_then(raster_image)
        .filter(|_| !cut && !body.is_truncated && total > 0);
    let text = if image.is_some() {
        None
    } else {
        decode(shown, textual, cut || body.is_truncated)
    };
    let value = json!({
        "size": total,
        "mediaType": media,
        "captureTruncated": body.is_truncated,
        "kind": if total == 0 {
            "empty"
        } else if image.is_some() {
            "image"
        } else if text.is_some() {
            "text"
        } else {
            "binary"
        },
        "shownBytes": if text.is_some() { shown.len() } else { 0 },
        "cut": text.is_some() && cut,
        "text": text,
    });
    let attachment = image.map(|mime_type| Content::Image {
        data: body.data.clone(),
        mime_type,
    });
    (value, attachment)
}

// MARK: Running

/// Awaits a host call unless the tool call is cancelled first.
async fn guarded<T>(future: impl Future<Output = NetworkResult<T>>) -> Result<T, ToolFailure> {
    let result = match current_cancellation() {
        Some(token) => tokio::select! {
            result = future => result,
            _ = token.cancelled() => return Err(ToolFailure::Cancelled),
        },
        None => future.await,
    };
    result.map_err(network_failure)
}

fn network_failure(error: NetworkError) -> ToolFailure {
    match error {
        NetworkError::Cancelled => ToolFailure::Cancelled,
        other => ToolFailure::Failed(other.to_string()),
    }
}

/// Awaits a host call whose failure does not matter to the answer (a count, a hint): `None`
/// when it failed, but a cancelled call is still cancelled.
async fn best_effort<T>(
    future: impl Future<Output = NetworkResult<T>>,
) -> Result<Option<T>, ToolFailure> {
    match guarded(future).await {
        Ok(value) => Ok(Some(value)),
        Err(ToolFailure::Cancelled) => Err(ToolFailure::Cancelled),
        Err(_) => Ok(None),
    }
}

/// Starts capture for an agent's call that keeps to `holds`, and leaves to the agents' session
/// a capture the start leaves on, whoever had started it (see [`super::left_running::start`]):
/// whether capture was already on cannot be told apart from a stop at the Mac under way. The
/// session's cleanup names that capture, so it never stops one started after it ended. Returns
/// the start's outcome and whether the capture runs on.
async fn start_for_agents(
    host: &ToolHost,
    network: &Arc<dyn NetworkHost>,
    holds: &Arc<dyn WorkPermit>,
    id: &str,
) -> Result<(Result<NetworkCaptureStatus, ToolFailure>, bool), ToolFailure> {
    let (starter, starting) = (network.clone(), id.to_owned());
    let captures = host.agent_captures.clone();
    let capture = async move {
        // Outside the call's cancellation, so the start is seen through.
        let started = starter.start_capture(&starting).await;
        let left = match &started {
            Ok(status) if status.is_capturing => Some(LeftRunning::NetworkCapture {
                capture: status.capture_id,
            }),
            Ok(status) => status
                .route_reset_pending
                .then_some(LeftRunning::NetworkRouteReset),
            Err(NetworkError::CaptureLeftRunning { capture_id, .. }) => {
                Some(LeftRunning::NetworkCapture {
                    capture: Some(*capture_id),
                })
            }
            // The Mac may have started its own capture since the operation
            // released the proxy. Only an idle route can still need a reset.
            Err(_) => starter
                .status(&starting)
                .await
                .is_ok_and(|s| !s.is_capturing && s.route_reset_pending)
                .then_some(LeftRunning::NetworkRouteReset),
        };
        let started = started.map_err(network_failure);
        // Still under the network turn, so a later call of the agents sees it.
        if let Some(LeftRunning::NetworkCapture { capture }) = &left {
            captures.started(&starting, *capture);
        }
        (started, left)
    };
    super::left_running::start(host, holds, id, NETWORK_CAPTURE, capture).await
}

/// Stop only removes the cleanup after a successful reset. A failed reset belongs
/// to this session even if the agent stopped a capture started at the Mac.
async fn stop_for_agents(
    host: &ToolHost,
    network: &Arc<dyn NetworkHost>,
    holds: &Arc<dyn WorkPermit>,
    id: &str,
) -> Result<(), ToolFailure> {
    let (stopper, stopping) = (network.clone(), id.to_owned());
    let captures = host.agent_captures.clone();
    let capture = async move {
        let stopped = guarded(stopper.stop_capture(&stopping)).await;
        let change = if stopped.is_ok() {
            WorkChange::Stopped(LeftRunning::NetworkCapture { capture: None })
        } else if stopper
            .status(&stopping)
            .await
            .is_ok_and(|s| s.route_reset_pending)
        {
            WorkChange::Started(LeftRunning::NetworkRouteReset)
        } else {
            WorkChange::Unchanged
        };
        if !matches!(change, WorkChange::Unchanged) {
            captures.stopped(&stopping);
        }
        (stopped, change)
    };
    let (outcome, _) =
        super::left_running::seen_through(host, holds, id, NETWORK_CAPTURE, capture).await?;
    outcome
}

/// Sets network conditions for an agent's call that keeps to `holds`, only on the capture the
/// agents started or took over with `network_start`. That capture stops when their session on
/// the device ends, and its conditions with it. Conditions on any other capture (one started at
/// the Mac) would outlive the session and reach whoever has the device next, so they are
/// refused.
async fn set_conditions_for_agents(
    host: &ToolHost,
    network: &Arc<dyn NetworkHost>,
    holds: &Arc<dyn WorkPermit>,
    device: &DeviceDescriptor,
    conditions: Option<NetworkConditions>,
) -> Result<NetworkCaptureStatus, ToolFailure> {
    let (network, id, name) = (network.clone(), device.id.clone(), device.name.clone());
    let captures = host.agent_captures.clone();
    let unit = async move {
        let applied = async {
            let current = guarded(network.status(&id)).await?;
            if !current.is_capturing {
                return Err(capture_off(&name));
            }
            if !captures.owns(&id, current.capture_id) {
                return Err(ToolFailure::Failed(format!(
                    "The network capture on {name} was not started by an agent, so an agent may not set its conditions: they would outlive your session on the device. Conditions can be set on a capture that network_start started or took over, which stops when your session on the device ends."
                )));
            }
            match current.capture_id {
                Some(capture) => {
                    guarded(network.set_conditions_on_capture(&id, capture, conditions)).await
                }
                None => guarded(network.set_conditions(&id, conditions)).await,
            }
        }
        .await;
        (applied, WorkChange::Unchanged)
    };
    let (outcome, _) =
        super::left_running::seen_through(host, holds, &device.id, NETWORK_CAPTURE, unit).await?;
    outcome
}

fn capture_off(device_name: &str) -> ToolFailure {
    ToolFailure::Failed(format!(
        "Network capture is off on {device_name}. Conditions apply to traffic through Tether's proxy, so call network_start first."
    ))
}

/// Runs one network call on `device`. With `since`, the call sees, lists and counts only the
/// requests that started after it (see `ToolSession::show_session_since`). `holds`, for an
/// agent's call, is told about a capture the call leaves on or stops, so the end of the agents'
/// session stops a capture they left running.
pub(super) async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &NetworkCall,
    since: Option<SystemTime>,
    remote_work: Option<&super::remote::RemoteWork>,
    report: &super::exec::CallReport,
    holds: Option<&Arc<dyn WorkPermit>>,
) -> Result<ToolOutput, ToolFailure> {
    let Some(shared) = host.network.as_ref() else {
        return Err(ToolFailure::Failed(
            "Network capture is not available in this build of Tether.".into(),
        ));
    };
    let network = shared.as_ref();
    let android = device.platform == DevicePlatform::Android;
    let id = device.id.as_str();
    // Use the exact status returned by this call. A later status query could see a
    // replacement capture started on the Mac while we were counting requests.
    let remember_capture = |status: &NetworkCaptureStatus| {
        if status.is_capturing
            && let (Some(work), Some(id)) = (remote_work, status.capture_id)
        {
            let _ = work.capture.set(id);
        }
    };
    // What the device recorded that this caller may see.
    let visible = |requests: Vec<NetworkRequest>| -> Vec<NetworkRequest> {
        match since {
            Some(since) => requests
                .into_iter()
                .filter(|request| request.started_at > since)
                .collect(),
            None => requests,
        }
    };
    // How many requests the device has recorded, when the host can say.
    let recorded = || async {
        Ok::<_, ToolFailure>(
            best_effort(network.requests(id))
                .await?
                .map(|requests| visible(requests).len()),
        )
    };
    match call {
        NetworkCall::Start => {
            let (status, started) = match holds {
                None => match remote_work {
                    Some(work) => work
                        .dispatch(network.start_capture_reporting(id))
                        .await?
                        .map_err(network_failure)?,
                    None => (guarded(network.start_capture(id)).await?, false),
                },
                Some(holds) => {
                    let (started, runs_on) = start_for_agents(host, shared, holds, id).await?;
                    let status = started?;
                    if !runs_on {
                        return Ok(super::left_running::cleanup_pending(
                            report,
                            "Network capture",
                            &device.name,
                        ));
                    }
                    (status, false)
                }
            };
            if started {
                remember_capture(&status);
            }
            if remote_work.is_some()
                && current_cancellation().is_some_and(|token| token.is_cancelled())
            {
                return Err(ToolFailure::Cancelled);
            }
            let text = status_text(&device.name, android, &status, recorded().await?);
            Ok(ToolOutput::text(format!(
                "Started network capture on {}.\n{text}",
                device.name
            ))
            .with_summary(format!("Start network capture on {}", device.name)))
        }
        NetworkCall::Stop => {
            let routing = best_effort(network.status(id)).await?.map(|s| s.routing);
            match holds {
                None => match remote_work {
                    Some(work) => work
                        .dispatch(network.stop_capture(id))
                        .await?
                        .map_err(network_failure)?,
                    None => guarded(network.stop_capture(id)).await?,
                },
                Some(holds) => stop_for_agents(host, shared, holds, id).await?,
            }
            if remote_work.is_some()
                && current_cancellation().is_some_and(|token| token.is_cancelled())
            {
                return Err(ToolFailure::Cancelled);
            }
            let mut text = format!("Stopped network capture on {}.", device.name);
            match recorded().await? {
                Some(0) => text.push_str(" Nothing was recorded."),
                Some(1) => text.push_str(" The 1 recorded request is kept until network_clear."),
                Some(count) => text.push_str(&format!(
                    " The {count} recorded requests are kept until network_clear."
                )),
                None => {}
            }
            if routing == Some(NetworkRouting::Automatic) {
                text.push_str(if android {
                    " Android's proxy setting is off again, so apps connect directly."
                } else {
                    " The simulator is off Tether's proxy."
                });
            }
            Ok(ToolOutput::text(text))
        }
        NetworkCall::Status { json } => {
            let status = guarded(network.status(id)).await?;
            remember_capture(&status);
            let count = visible(guarded(network.requests(id)).await?).len();
            Ok(ToolOutput::text(if *json {
                status_json(&device.name, android, &status, count).to_string()
            } else {
                status_text(&device.name, android, &status, Some(count))
            }))
        }
        NetworkCall::Requests {
            filter,
            limit,
            json: true,
        } => {
            let now = SystemTime::now();
            let requests = visible(guarded(network.requests(id)).await?);
            let status = best_effort(network.status(id)).await?;
            Ok(ToolOutput::text(
                request_list_json(&requests, filter, *limit, now, status.as_ref()).to_string(),
            ))
        }
        NetworkCall::Requests { filter, limit, .. } => {
            let requests = visible(guarded(network.requests(id)).await?);
            let mut text = request_list(&device.name, &requests, filter, *limit);
            if requests.is_empty()
                && let Some(status) = best_effort(network.status(id)).await?
            {
                text.push_str(if status.is_capturing {
                    " Capture is on but nothing has come through yet; network_status says what is still needed."
                } else {
                    " Capture is off; call network_start."
                });
            }
            Ok(ToolOutput::text(text))
        }
        NetworkCall::Request {
            id: request_id,
            bodies,
            max_body_bytes,
            curl,
            json,
        } => {
            let requests = visible(guarded(network.requests(id)).await?);
            let Some(request) = requests.iter().find(|r| r.id == *request_id) else {
                return Err(ToolFailure::Failed(format!(
                    "There is no request #{request_id} recorded on {}. network_requests lists the ids that are.",
                    device.name
                )));
            };
            if *json {
                return request_detail_json(network, request, *bodies, *max_body_bytes, *curl)
                    .await
                    .map(|output| {
                        output.with_summary(format!("Read network request #{request_id}"))
                    });
            }
            let mut sections = vec![request_heading(request, &device.name)];
            if request.kind != NetworkKind::Tunnel {
                sections.push(headers_section("Request headers", &request.request_headers));
                sections.push(headers_section(
                    "Response headers",
                    &request.response_headers,
                ));
                for (part, label, wanted) in [
                    (
                        NetworkBodyPart::Request,
                        "Request body",
                        matches!(bodies, BodySelection::Request | BodySelection::Both),
                    ),
                    (
                        NetworkBodyPart::Response,
                        "Response body",
                        matches!(bodies, BodySelection::Response | BodySelection::Both),
                    ),
                ] {
                    if !wanted {
                        continue;
                    }
                    let body = guarded(network.body(request.id, part)).await?;
                    let fallback = match part {
                        NetworkBodyPart::Request => request.request_header("content-type"),
                        NetworkBodyPart::Response => request.response_header("content-type"),
                    };
                    sections.push(
                        if body.is_none()
                            && part == NetworkBodyPart::Response
                            && matches!(request.state, NetworkState::Pending)
                        {
                            format!("{label}: none yet; the request is still pending.")
                        } else {
                            body_section(label, body.as_ref(), fallback, *max_body_bytes)
                        },
                    );
                }
            }
            if *curl {
                let command = guarded(network.curl_command(request.id)).await?;
                sections.push(format!("cURL:\n{command}"));
            }
            Ok(ToolOutput::text(sections.join("\n\n"))
                .with_summary(format!("Read network request #{request_id}")))
        }
        NetworkCall::Clear => {
            // Everything goes, so a caller who sees only part of it is not told how much.
            let count = if since.is_some() {
                None
            } else {
                recorded().await?
            };
            guarded(network.clear(id)).await?;
            Ok(ToolOutput::text(match count {
                Some(0) => format!(
                    "Nothing was recorded on {}, so nothing was cleared.",
                    device.name
                ),
                Some(count) => format!(
                    "Cleared the {} recorded on {}.",
                    plural(count, "request", "requests"),
                    device.name
                ),
                None => format!("Cleared everything recorded on {}.", device.name),
            }))
        }
        NetworkCall::SetConditions { conditions } => {
            let status = match holds {
                None => {
                    let current = guarded(network.status(id)).await?;
                    if !current.is_capturing {
                        return Err(capture_off(&device.name));
                    }
                    guarded(network.set_conditions(id, conditions.clone())).await?
                }
                Some(holds) => {
                    set_conditions_for_agents(host, shared, holds, device, conditions.clone())
                        .await?
                }
            };
            let text = match &status.conditions {
                None if conditions.is_none() => format!(
                    "Lifted network conditions on {}; its traffic runs at full speed.",
                    device.name
                ),
                None => format!(
                    "These conditions change nothing, so none are applied on {}; its traffic runs at full speed.",
                    device.name
                ),
                Some(applied) => {
                    let scope = match status.routing {
                        NetworkRouting::Automatic if android => {
                            "Apps that follow Android's proxy setting are affected from their next connection, apps already running included."
                        }
                        NetworkRouting::Automatic => {
                            "If an app's traffic is missing, relaunch it (launch_app with terminate_running)."
                        }
                        NetworkRouting::Manual => {
                            "Only traffic the phone sends through its Wi-Fi proxy setting is affected."
                        }
                    };
                    format!(
                        "Applied network conditions on {}: {}.\nThey affect only HTTP and HTTPS traffic through Tether's proxy; other traffic is untouched. {scope} Affected requests are marked in network_requests. The conditions end when capture stops, or call network_set_conditions with preset \"off\".",
                        device.name,
                        applied.summary()
                    )
                }
            };
            Ok(ToolOutput::text(text).with_summary(match conditions {
                Some(c) => format!("Set {} network on {}", c.label, device.name),
                None => format!("Lift network conditions on {}", device.name),
            }))
        }
        NetworkCall::ExportHar { path } => {
            let only = match since {
                Some(_) => Some(
                    visible(guarded(network.requests(id)).await?)
                        .iter()
                        .map(|request| request.id)
                        .collect(),
                ),
                None => None,
            };
            let data = guarded(network.export_har(id, only)).await?;
            let explicit_file = path
                .as_deref()
                .filter(|p| p.extension().is_some() && !p.is_dir());
            let destination = match explicit_file {
                Some(file) => file.to_path_buf(),
                None => {
                    let folder = path.clone().unwrap_or_else(|| host.paths.downloads.clone());
                    unused_name(&folder, &default_har_name(&device.name, Local::now()))
                }
            };
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    ToolFailure::Failed(format!("Could not create {}: {e}.", parent.display()))
                })?;
            }
            std::fs::write(&destination, &data).map_err(|e| {
                ToolFailure::Failed(format!("Could not write {}: {e}.", destination.display()))
            })?;
            let entries = serde_json::from_slice::<Value>(&data)
                .ok()
                .and_then(|har| har.pointer("/log/entries")?.as_array().map(Vec::len));
            let what = entries.map_or("the recorded requests".to_owned(), |count| {
                plural(count, "request", "requests")
            });
            Ok(ToolOutput::text(format!(
                "Saved {what} of {} as a HAR 1.2 file to {}. It holds everything as recorded, credentials included.",
                device.name,
                destination.display()
            )))
        }
    }
}

/// `network_request` as JSON: the request with its headers, the chosen bodies and, when asked,
/// the cURL command. A body that is a whole raster image follows as an image.
async fn request_detail_json(
    network: &dyn NetworkHost,
    request: &NetworkRequest,
    bodies: BodySelection,
    max_body_bytes: usize,
    curl: bool,
) -> Result<ToolOutput, ToolFailure> {
    let mut value = request_json(request, None);
    value["requestHeaders"] = headers_json(&request.request_headers);
    value["responseHeaders"] = headers_json(&request.response_headers);
    let mut images = Vec::new();
    if request.kind != NetworkKind::Tunnel {
        for (part, key, wanted) in [
            (
                NetworkBodyPart::Request,
                "requestBody",
                matches!(bodies, BodySelection::Request | BodySelection::Both),
            ),
            (
                NetworkBodyPart::Response,
                "responseBody",
                matches!(bodies, BodySelection::Response | BodySelection::Both),
            ),
        ] {
            if !wanted {
                continue;
            }
            let body = guarded(network.body(request.id, part)).await?;
            let fallback = match part {
                NetworkBodyPart::Request => request.request_header("content-type"),
                NetworkBodyPart::Response => request.response_header("content-type"),
            };
            let (json, image) = body_json(body.as_ref(), fallback, max_body_bytes);
            value[key] = json;
            if let Some(image) = image {
                value[format!("{key}Image")] = json!(images.len());
                images.push(image);
            }
        }
    }
    if curl {
        value["curl"] = json!(guarded(network.curl_command(request.id)).await?);
    }
    let mut output = ToolOutput::text(value.to_string());
    output.content.extend(images);
    Ok(output)
}

/// The top of `network_request`: what the request was and how it went.
fn request_heading(request: &NetworkRequest, device: &str) -> String {
    let mut lines = vec![match request.kind {
        NetworkKind::Tunnel => format!(
            "#{} CONNECT {} (an encrypted tunnel)",
            request.id, request.url
        ),
        NetworkKind::WebSocket => format!(
            "#{} {} {} (WebSocket handshake; the messages are not recorded)",
            request.id, request.method, request.url
        ),
        NetworkKind::Http => format!("#{} {} {}", request.id, request.method, request.url),
    }];
    lines.push(format!("Device: {device}"));
    lines.push(format!(
        "State: {}",
        match &request.state {
            NetworkState::Pending => "pending (no response yet)".to_owned(),
            NetworkState::Receiving => "receiving (the response body is still arriving)".to_owned(),
            NetworkState::Completed => "completed".to_owned(),
            NetworkState::Failed(reason) => format!("failed: {reason}"),
        }
    ));
    if request.kind == NetworkKind::Tunnel {
        lines.push(
            match request.state {
                NetworkState::Completed => {
                    "Tether passed this connection through without reading it (an excluded host, or one known to pin its certificate)."
                }
                NetworkState::Failed(_) => {
                    "Tether did not read this connection: the device refused Tether's certificate, so it is not trusted yet or the app pins its own."
                }
                _ => "Tether is not reading this connection; only its host is known.",
            }
            .into(),
        );
    } else {
        if let Some(status) = request.status {
            lines.push(format!("Status: {status}"));
        }
        if let Some(version) = &request.http_version {
            lines.push(format!("HTTP version: {version}"));
        }
    }
    if let Some(conditions) = &request.conditions {
        lines.push(format!(
            "Network conditions: {conditions} (Tether slowed or failed this on purpose; the timings include it)"
        ));
    }
    lines.push(format!("Started: {}", utc(request.started_at)));
    if let Some(time) = request.time_to_response() {
        lines.push(format!("Time to response headers: {}", duration(time)));
    }
    if let Some(time) = request.duration() {
        lines.push(format!("Total time: {}", duration(time)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn parse(tool: Tool, value: Value) -> Result<NetworkCall, ToolFailure> {
        let map = args(value);
        NetworkCall::parse(tool, &Args::new(name(tool), &map), Path::new("/Users/me"))
    }

    fn invalid(tool: Tool, value: Value) -> String {
        match parse(tool, value) {
            Err(ToolFailure::Invalid(message)) => message,
            other => panic!("expected invalid, got {other:?}"),
        }
    }

    #[test]
    fn parses_the_requests_filters() {
        let call = parse(
            Tool::NetworkRequests,
            json!({"url_contains": "API", "method": "post", "status": "4XX", "after_id": 7, "limit": "20"}),
        )
        .unwrap();
        assert_eq!(
            call,
            NetworkCall::Requests {
                filter: RequestFilter {
                    url_contains: Some("api".into()),
                    method: Some("POST".into()),
                    status: Some(StatusFilter::Class(4)),
                    after_id: Some(7),
                    ..RequestFilter::default()
                },
                limit: 20,
                json: false,
            }
        );
        assert_eq!(
            parse(Tool::NetworkRequests, json!({})).unwrap(),
            NetworkCall::Requests {
                filter: RequestFilter::default(),
                limit: 50,
                json: false,
            }
        );
    }

    #[test]
    fn parses_the_json_format_and_the_paging_filters() {
        let call = parse(
            Tool::NetworkRequests,
            json!({"format": "json", "before_id": 40, "changed_after": "2026-01-31T09:30:00.250Z"}),
        )
        .unwrap();
        let NetworkCall::Requests { filter, json, .. } = call else {
            unreachable!()
        };
        assert!(json);
        assert_eq!(filter.before_id, Some(40));
        assert_eq!(
            filter.changed_after,
            Some(SystemTime::from(
                DateTime::parse_from_rfc3339("2026-01-31T09:30:00.250Z").unwrap()
            ))
        );
        assert_eq!(
            parse(Tool::NetworkStatus, json!({"format": "json"})).unwrap(),
            NetworkCall::Status { json: true }
        );
        assert_eq!(
            invalid(Tool::NetworkRequests, json!({"changed_after": "now"})),
            "network_requests: \"changed_after\" must be an RFC 3339 time such as \"2026-01-31T09:30:00.000Z\"."
        );
        assert!(parse(Tool::NetworkRequest, json!({"id": 1, "format": "xml"})).is_err());
    }

    #[test]
    fn changed_after_matches_a_start_a_response_or_an_end() {
        let mut request = completed(1, "GET", "https://example.com/", 200);
        request.started_at = at(10);
        request.responded_at = Some(at(20));
        request.finished_at = Some(at(30));
        let after = |seconds| RequestFilter {
            changed_after: Some(at(seconds)),
            ..RequestFilter::default()
        };
        assert!(after(5).matches(&request));
        assert!(after(25).matches(&request));
        assert!(!after(30).matches(&request));
        request.finished_at = None;
        assert!(!after(25).matches(&request));
    }

    #[test]
    fn status_filters_accept_codes_classes_and_error() {
        let status =
            |value: Value| match parse(Tool::NetworkRequests, json!({"status": value})).unwrap() {
                NetworkCall::Requests { filter, .. } => filter.status,
                _ => unreachable!(),
            };
        assert_eq!(status(json!("404")), Some(StatusFilter::Exact(404)));
        assert_eq!(status(json!(503)), Some(StatusFilter::Exact(503)));
        assert_eq!(status(json!("5xx")), Some(StatusFilter::Class(5)));
        assert_eq!(status(json!(" Error ")), Some(StatusFilter::Error));
        assert_eq!(status(json!("")), None);
        for bad in [
            "6xx", "0xx", "xx", "4x", "99", "1000", "ok", "40x", "+404", "12xx",
        ] {
            assert_eq!(
                invalid(Tool::NetworkRequests, json!({"status": bad})),
                "network_requests: \"status\" must be a status code such as \"404\", a class such as \"4xx\", or \"error\"."
            );
        }
        assert!(parse(Tool::NetworkRequests, json!({"status": true})).is_err());
    }

    #[test]
    fn limits_and_ids_are_validated() {
        assert_eq!(
            invalid(Tool::NetworkRequests, json!({"limit": 201})),
            "network_requests: \"limit\" must be a whole number from 1 to 200."
        );
        assert_eq!(
            invalid(Tool::NetworkRequests, json!({"limit": 0})),
            "network_requests: \"limit\" must be a whole number from 1 to 200."
        );
        assert!(parse(Tool::NetworkRequests, json!({"after_id": -1})).is_err());
        assert_eq!(
            invalid(Tool::NetworkRequest, json!({})),
            "network_request: \"id\" is required."
        );
        assert_eq!(
            invalid(Tool::NetworkRequest, json!({"id": "abc"})),
            "network_request: \"id\" must be a request id from network_requests, such as \"#12\"."
        );
        for id in [json!("#12"), json!("12"), json!(12), json!(" #12 ")] {
            assert_eq!(
                parse(Tool::NetworkRequest, json!({"id": id})).unwrap(),
                NetworkCall::Request {
                    id: 12,
                    bodies: BodySelection::Both,
                    max_body_bytes: 16_384,
                    curl: false,
                    json: false,
                }
            );
        }
        assert_eq!(
            invalid(
                Tool::NetworkRequest,
                json!({"id": 1, "max_body_bytes": 262_145})
            ),
            "network_request: \"max_body_bytes\" must be a whole number from 1 to 262144."
        );
        assert_eq!(
            invalid(Tool::NetworkRequest, json!({"id": 1, "body": "some"})),
            "network_request: \"body\" must be one of \"none\", \"request\", \"response\", \"both\"."
        );
    }

    #[test]
    fn har_paths_are_absolute_and_end_in_har() {
        assert_eq!(
            parse(Tool::NetworkExportHar, json!({"path": "~/out/a.HAR"})).unwrap(),
            NetworkCall::ExportHar {
                path: Some(PathBuf::from("/Users/me/out/a.HAR"))
            }
        );
        assert_eq!(
            parse(Tool::NetworkExportHar, json!({"path": "/tmp/folder"})).unwrap(),
            NetworkCall::ExportHar {
                path: Some(PathBuf::from("/tmp/folder"))
            }
        );
        assert_eq!(
            invalid(Tool::NetworkExportHar, json!({"path": "out.har"})),
            "network_export_har: \"path\" must be an absolute path on this Mac."
        );
        assert_eq!(
            invalid(Tool::NetworkExportHar, json!({"path": "/tmp/a.json"})),
            "network_export_har: \"path\" must end in .har, or be a folder."
        );
    }

    #[test]
    fn sizes_and_durations() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1234), "1.2 KB");
        assert_eq!(bytes(3 * 1024 * 1024 + 512 * 1024), "3.5 MB");
        assert_eq!(duration(Duration::from_millis(134)), "134 ms");
        assert_eq!(duration(Duration::from_millis(1250)), "1.2 s");
    }

    fn completed(id: u64, method: &str, url: &str, status: u16) -> NetworkRequest {
        let mut r = NetworkRequest::new(id, "D", method, url, "example.com", at(1000));
        r.state = NetworkState::Completed;
        r.status = Some(status);
        r.finished_at = Some(at(1001));
        r
    }

    #[test]
    fn filters_combine() {
        let a = completed(1, "GET", "https://example.com/Items", 200);
        let b = completed(2, "POST", "https://example.com/items", 404);
        let mut c = completed(3, "GET", "https://example.com/other", 503);
        c.state = NetworkState::Failed("boom".into());
        let mut pending =
            NetworkRequest::new(4, "D", "GET", "https://example.com/items", "e", at(1));
        pending.status = None;
        let all = [a, b, c, pending];
        let ids = |filter: RequestFilter| -> Vec<u64> {
            all.iter()
                .filter(|r| filter.matches(r))
                .map(|r| r.id)
                .collect()
        };
        assert_eq!(ids(RequestFilter::default()), [1, 2, 3, 4]);
        assert_eq!(
            ids(RequestFilter {
                url_contains: Some("items".into()),
                ..Default::default()
            }),
            [1, 2, 4]
        );
        assert_eq!(
            ids(RequestFilter {
                method: Some("GET".into()),
                status: Some(StatusFilter::Error),
                ..Default::default()
            }),
            [3]
        );
        assert_eq!(
            ids(RequestFilter {
                status: Some(StatusFilter::Class(5)),
                ..Default::default()
            }),
            [3]
        );
        assert_eq!(
            ids(RequestFilter {
                status: Some(StatusFilter::Exact(404)),
                after_id: Some(1),
                ..Default::default()
            }),
            [2]
        );
        assert_eq!(
            ids(RequestFilter {
                after_id: Some(4),
                ..Default::default()
            }),
            Vec::<u64>::new()
        );
    }

    #[test]
    fn bodies_are_text_binary_cut_or_missing() {
        let json_body =
            NetworkBody::new(&b"{\"a\":1}"[..], Some("application/json; charset=utf-8"));
        assert_eq!(
            body_section("Response body", Some(&json_body), None, 100),
            "Response body (7 B, application/json):\n{\"a\":1}"
        );
        // No content type on the body: the header's is used; plain UTF-8 is text anyway.
        let plain = NetworkBody::new(&b"hello"[..], None);
        assert_eq!(
            body_section("Request body", Some(&plain), None, 100),
            "Request body (5 B, unknown type):\nhello"
        );
        assert_eq!(
            body_section("Request body", Some(&plain), Some("text/x-note"), 100),
            "Request body (5 B, text/x-note):\nhello"
        );
        let png = NetworkBody::new(&[0x89u8, 0x50, 0x4E, 0x47, 0, 1, 2][..], Some("image/png"));
        assert_eq!(
            body_section("Response body", Some(&png), None, 100),
            "Response body: binary, 7 B, image/png; not shown."
        );
        // Valid UTF-8 with NUL bytes under a non-text type is binary.
        let zeros = NetworkBody::new(&b"ab\0cd"[..], Some("application/octet-stream"));
        assert!(body_section("B", Some(&zeros), None, 100).contains("binary"));
        // A text type with broken UTF-8 is still text.
        let broken = NetworkBody::new(&b"caf\xE9"[..], Some("text/plain"));
        assert_eq!(
            body_section("B", Some(&broken), None, 100),
            "B (4 B, text/plain):\ncaf\u{FFFD}"
        );
        assert_eq!(
            body_section("Request body", None, None, 100),
            "Request body: none."
        );
        assert_eq!(
            body_section(
                "Request body",
                Some(&NetworkBody::new(&b""[..], None)),
                None,
                100
            ),
            "Request body: empty."
        );
    }

    #[test]
    fn a_cut_never_splits_a_character_and_says_so() {
        let body = NetworkBody::new("héllo wörld".as_bytes(), Some("text/plain"));
        // 'é' is two bytes: cutting after 2 bytes would split it.
        let text = body_section("Response body", Some(&body), None, 2);
        assert_eq!(
            text,
            "Response body (13 B, text/plain):\nh\n[Showing the first 2 of 13 bytes; pass a larger max_body_bytes to see more.]"
        );
        let mut big = NetworkBody::new(vec![b'a'; MAX_BODY_BYTES + 10], Some("text/plain"));
        assert!(
            body_section("B", Some(&big), None, MAX_BODY_BYTES)
                .contains("max_body_bytes allows at most 262144.")
        );
        big.is_truncated = true;
        let both = body_section("B", Some(&big), None, 10);
        assert!(
            both.contains("[Showing the first 10 of 262154 bytes;"),
            "{both}"
        );
        assert!(
            both.contains("[Tether's capture kept only the first 256.0 KB"),
            "{both}"
        );
        // The capture's own cut can split a character; that is not a reason for "binary".
        let mut cut = NetworkBody::new(
            [b"abc".as_slice(), &"é".as_bytes()[..1]].concat(),
            Some("application/xml-ish"),
        );
        cut.is_truncated = true;
        let shown = body_section("B", Some(&cut), None, 100);
        assert!(
            shown.starts_with("B (4 B, application/xml-ish):\nabc\n[Tether's capture kept only"),
            "{shown}"
        );
    }

    #[test]
    fn status_text_when_off_and_automatic() {
        let mut status = NetworkCaptureStatus::new("D");
        assert_eq!(
            status_text("Fake iPhone", false, &status, Some(0)),
            "Network capture on Fake iPhone is off. Nothing is recorded. Call network_start to begin."
        );
        assert_eq!(
            status_text("Fake iPhone", false, &status, Some(3)),
            "Network capture on Fake iPhone is off. 3 requests are recorded, kept until network_clear. Call network_start to begin."
        );
        assert_eq!(
            status_text("Fake iPhone", false, &status, None),
            "Network capture on Fake iPhone is off. Call network_start to begin."
        );
        status.is_capturing = true;
        status.routing = NetworkRouting::Automatic;
        status.proxy_host = Some("127.0.0.1".into());
        status.proxy_port = Some(9091);
        let text = status_text("Fake iPhone", false, &status, Some(1));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "Network capture on Fake iPhone is on: proxy 127.0.0.1:9091. 1 request recorded."
        );
        assert!(lines[2].contains("captures Safari and web views"), "{text}");
        assert!(
            lines[2].contains("newly launched apps using URLSession"),
            "{text}"
        );
        assert_eq!(lines.len(), 3);
        status.conditions = Some(NetworkConditionsPreset::ThreeG.conditions());
        let text = status_text("Fake iPhone", false, &status, Some(1));
        assert!(
            text.ends_with("Network conditions: 3G: +100 ms latency, 780 kbit/s down, 330 kbit/s up. They slow or fail only traffic through Tether's proxy and end when capture stops."),
            "{text}"
        );
    }

    fn manual() -> NetworkCaptureStatus {
        let mut status = NetworkCaptureStatus::new("P");
        status.is_capturing = true;
        status.proxy_host = Some("192.168.1.20".into());
        status.proxy_port = Some(9090);
        status.certificate_download_url = Some("http://192.168.1.20:9090/".into());
        status
    }

    #[test]
    fn status_text_marks_each_manual_step() {
        let steps = |status: &NetworkCaptureStatus| -> Vec<String> {
            status_text("Fake Phone", false, status, Some(0))
                .lines()
                .skip(2)
                .map(str::to_owned)
                .collect()
        };
        let mut status = manual();
        let text = status_text("Fake Phone", false, &status, Some(0));
        assert!(
            text.contains("ask the person with the device (request_user)"),
            "{text}"
        );
        let lines = steps(&status);
        assert!(
            lines[0].starts_with("1. [not done] Set the Wi-Fi HTTP proxy to 192.168.1.20:9090")
        );
        assert!(lines[1].starts_with("2. [not done] Open http://192.168.1.20:9090/ in Safari"));
        assert!(lines[2].starts_with("3. [not done] Turn on full trust"));
        assert!(lines[2].contains("Settings > General > About > Certificate Trust Settings"));

        status.has_seen_traffic = true;
        status.has_downloaded_certificate = true;
        let lines = steps(&status);
        assert!(lines[0].starts_with("1. [done]") && lines[1].starts_with("2. [done]"));
        assert!(lines[2].starts_with("3. [not done]"));

        status.certificate_trust = CertificateTrust::Rejected;
        let lines = steps(&status);
        assert!(lines[2].starts_with("3. [not done]"));
        assert!(
            lines[2].contains("The device is refusing the certificate, so this step is missing or the app pins its own certificate."),
            "{lines:?}"
        );

        // Trusted implies the certificate was installed, even if the download was not seen.
        status.has_downloaded_certificate = false;
        status.certificate_trust = CertificateTrust::Trusted;
        let text = status_text("Fake Phone", false, &status, Some(4));
        assert!(text.contains("all three steps are done"), "{text}");
        let lines = steps(&status);
        assert!(lines.iter().all(|l| l.contains("[done]")), "{lines:?}");
    }

    #[test]
    fn the_list_says_how_many_it_shows() {
        let requests: Vec<NetworkRequest> = (1..=5)
            .map(|id| completed(id, "GET", &format!("https://example.com/{id}"), 200))
            .collect();
        let none = RequestFilter::default();
        let text = request_list("Fake iPhone", &requests, &none, 50);
        assert_eq!(
            text.lines().next().unwrap(),
            "Showing 5 of 5 requests recorded on Fake iPhone."
        );
        let text = request_list("Fake iPhone", &requests, &none, 2);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "Showing the newest 2 of 5 requests recorded on Fake iPhone."
        );
        assert!(
            lines[1].starts_with("#4 ") && lines[2].starts_with("#5 "),
            "{text}"
        );
        let filter = RequestFilter {
            after_id: Some(2),
            ..Default::default()
        };
        assert_eq!(
            request_list("Fake iPhone", &requests, &filter, 50)
                .lines()
                .next()
                .unwrap(),
            "Showing 3 of 3 matching requests (5 recorded on Fake iPhone)."
        );
        let filter = RequestFilter {
            after_id: Some(5),
            ..Default::default()
        };
        assert_eq!(
            request_list("Fake iPhone", &requests, &filter, 50),
            "No requests match (5 requests recorded on Fake iPhone)."
        );
        assert_eq!(
            request_list("Fake iPhone", &[], &none, 50),
            "No requests are recorded on Fake iPhone."
        );
    }

    #[test]
    fn a_line_per_request_kind_and_state() {
        let mut ok = completed(12, "GET", "https://api.example.com/v1/items?page=2", 200);
        ok.response_headers = vec![NetworkHeader::new(
            "Content-Type",
            "application/json; charset=utf-8",
        )];
        ok.response_body_size = 1234;
        ok.finished_at = Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_000_134));
        ok.started_at = SystemTime::UNIX_EPOCH + Duration::from_millis(1_000_000);
        assert_eq!(
            request_line(&ok),
            "#12 | GET | 200 | https://api.example.com/v1/items?page=2 | application/json | 1.2 KB | 134 ms"
        );
        let pending = NetworkRequest::new(
            13,
            "D",
            "POST",
            "https://example.com/p",
            "example.com",
            at(5),
        );
        assert_eq!(
            request_line(&pending),
            "#13 | POST | pending | https://example.com/p | - | - | -"
        );
        let mut failed = NetworkRequest::new(
            14,
            "D",
            "GET",
            "https://example.com/f",
            "example.com",
            at(5),
        );
        failed.state = NetworkState::Failed("The server closed the connection.".into());
        failed.finished_at = Some(at(7));
        assert_eq!(
            request_line(&failed),
            "#14 | GET | failed: The server closed the connection. | https://example.com/f | - | - | 2.0 s"
        );
        let mut tunnel = NetworkRequest::new(
            15,
            "D",
            "CONNECT",
            "https://pinned.example.com:443",
            "pinned.example.com",
            at(5),
        );
        tunnel.kind = NetworkKind::Tunnel;
        tunnel.state = NetworkState::Failed("The device refused the certificate.".into());
        assert_eq!(
            request_line(&tunnel),
            "#15 | tunnel | pinned.example.com | not read: The device refused the certificate."
        );
        tunnel.state = NetworkState::Completed;
        assert_eq!(
            request_line(&tunnel),
            "#15 | tunnel | pinned.example.com | passed through unread"
        );
        let mut socket = completed(16, "GET", "wss://example.com/live", 101);
        socket.kind = NetworkKind::WebSocket;
        assert!(request_line(&socket).starts_with("#16 | GET (WebSocket) | 101 | "));
        let long = completed(
            17,
            "GET",
            &format!("https://example.com/{}", "a".repeat(400)),
            200,
        );
        assert!(request_line(&long).contains('…'));
    }
}
