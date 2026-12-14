//! The Network tab, as the Mac's: **App Metrics** (the URLSession metrics Debug apps log with
//! `TetherNetworkMetrics`, on iOS simulators, where the tab opens) and **Proxy** (the HTTP and
//! HTTPS traffic recorded through Tether's capture proxy).
//!
//! The proxy's list follows the device while a capture runs and the tab shows it: every [`POLL`]
//! it asks `network_requests` for what changed since the read before, and keeps at most
//! [`MOST_KEPT`] requests. A request opens on its headers, its bodies (no more than
//! [`BODY_BYTES`] of each) and its timings, read with `network_request`. The app metrics come
//! from `read_logs`, kept at most [`MOST_METRICS`], read on the same beat between Start Capture
//! and Stop Capture.

use std::time::{Duration, Instant};

use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde_json::{Map, Value, json};

use super::super::input::Key;
use super::super::panel::fit_text;
use super::calls::all_text;
use super::reports::{Log, OVERLAP, POLL, parse_logs};
use super::table::{self, Line, Page, bytes, clean, duration, result_of};
use super::{Answer, Ask, Context, Cursor, Effects, Field, Tab, Ui, dim, json_of, selected};

/// Kinds of call.
const STATUS: u32 = 1;
const LIST: u32 = 2;
const DETAIL: u32 = 3;
const CURL: u32 = 4;
const ACTION: u32 = 5;
const METRICS: u32 = 6;

/// The most requests kept in the list.
pub const MOST_KEPT: usize = 500;
/// The most requests one read brings.
const READ_LIMIT: u64 = 200;
/// The most app metrics kept, as on the Mac.
const MOST_METRICS: usize = 2000;
/// The most bytes of a body read for the detail.
const BODY_BYTES: u64 = 8192;
/// The most lines of a body drawn.
const BODY_LINES: usize = 400;
/// What the app metrics are logged under.
const SUBSYSTEM: &str = "dev.tether.network-metrics";

/// Questions.
const EXPORT: u32 = 1;
const LATENCY: u32 = 2;
const DOWNLOAD: u32 = 3;
const UPLOAD: u32 = 4;
const FAILURE: u32 = 5;
const HOSTS: u32 = 6;
const PRESET: u32 = 20;
const SHOW: u32 = 40;

/// Lines of the detail and conditions pages that can be chosen.
const BACK: u32 = 1;
const PART: u32 = 2;
const CONDITIONS: u32 = 3;
const FIELD: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Metrics,
    Proxy,
}

/// What the status filter lets through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Show {
    #[default]
    All,
    Errors,
    Class(u64),
}

impl Show {
    const ALL: [(char, Show, &'static str); 6] = [
        ('a', Show::All, "All"),
        ('e', Show::Errors, "Errors Only"),
        ('2', Show::Class(2), "2xx"),
        ('3', Show::Class(3), "3xx"),
        ('4', Show::Class(4), "4xx"),
        ('5', Show::Class(5), "5xx"),
    ];

    fn title(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, show, _)| *show == self)
            .map_or("All", |(_, _, title)| title)
    }
}

/// One request of the list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    pub id: u64,
    pub tunnel: bool,
    /// `pending`, `receiving`, `completed` or `failed`.
    pub state: String,
    pub error: Option<String>,
    pub method: String,
    pub url: String,
    pub host: String,
    pub path: String,
    pub status: Option<u64>,
    pub version: Option<String>,
    pub request_size: u64,
    pub response_size: u64,
    pub started: Option<DateTime<Utc>>,
    pub to_response: Option<u64>,
    pub duration: Option<u64>,
    /// The conditions it went through, when some slowed or failed it.
    pub conditions: Option<String>,
}

impl Request {
    fn parse(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let number = |key: &str| value.get(key).and_then(Value::as_u64);
        Some(Self {
            id: number("id")?,
            tunnel: text("kind").as_deref() == Some("tunnel"),
            state: text("state").unwrap_or_default(),
            error: text("error"),
            method: text("method").unwrap_or_default(),
            url: text("url").unwrap_or_default(),
            host: text("host").unwrap_or_default(),
            path: text("path").unwrap_or_default(),
            status: number("status"),
            version: text("httpVersion"),
            request_size: number("requestBodySize").unwrap_or(0),
            response_size: number("responseBodySize").unwrap_or(0),
            started: text("startedAt")
                .and_then(|at| DateTime::parse_from_rfc3339(&at).ok())
                .map(|at| at.with_timezone(&Utc)),
            to_response: number("timeToResponseMs"),
            duration: number("durationMs"),
            conditions: text("conditions"),
        })
    }

    fn failed(&self) -> bool {
        self.state == "failed" || self.status.is_some_and(|status| status >= 400)
    }

    /// The short mark before its method, and its colour.
    fn badge(&self) -> (String, &'static str) {
        match (self.status, self.state.as_str()) {
            (_, "failed") => ("✕".into(), "31"),
            _ if self.tunnel => ("TLS".into(), "2"),
            (Some(status), _) => (
                status.to_string(),
                match status {
                    200..300 => "32",
                    300..400 => "33",
                    400.. => "31",
                    _ => "",
                },
            ),
            _ => ("…".into(), "2"),
        }
    }
}

/// The conditions a capture runs under.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Conditions {
    pub label: String,
    pub latency_ms: u64,
    pub download_kbps: u64,
    pub upload_kbps: u64,
    pub failure_percent: u64,
    pub offline: bool,
    pub hosts: Vec<String>,
}

/// What `network_status` said.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub capturing: bool,
    /// The person sets the device's proxy by hand.
    pub manual: bool,
    pub certificate_step: Option<String>,
    pub seen_traffic: bool,
    pub conditions: Option<Conditions>,
    pub presets: Vec<(String, String)>,
    pub recorded: u64,
    /// Tether's own account, with what to set up.
    pub text: String,
}

pub fn parse_status(result: &Value) -> Option<Status> {
    let value = json_of(result)?;
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    value.get("capturing")?;
    let conditions = value.get("conditions").filter(|c| c.is_object()).map(|c| {
        let number = |key: &str| c.get(key).and_then(Value::as_u64).unwrap_or(0);
        Conditions {
            label: c
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Custom")
                .to_owned(),
            latency_ms: number("latencyMs"),
            download_kbps: number("downloadKbps"),
            upload_kbps: number("uploadKbps"),
            failure_percent: number("failurePercent"),
            offline: c.get("offline").and_then(Value::as_bool) == Some(true),
            hosts: c
                .get("hosts")
                .and_then(Value::as_array)
                .map(|hosts| {
                    hosts
                        .iter()
                        .filter_map(|h| h.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        }
    });
    Some(Status {
        capturing: flag("capturing"),
        manual: text("routing").as_deref() == Some("manual"),
        certificate_step: text("certificateStep"),
        seen_traffic: flag("seenTraffic"),
        conditions,
        presets: value
            .get("presets")
            .and_then(Value::as_array)
            .map(|presets| {
                presets
                    .iter()
                    .filter_map(|p| {
                        Some((
                            p.get("id")?.as_str()?.to_owned(),
                            p.get("title")?.as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        recorded: value.get("recorded").and_then(Value::as_u64).unwrap_or(0),
        text: text("text").unwrap_or_default(),
    })
}

/// What one `network_requests` read brought.
#[derive(Debug, Clone, Default)]
pub struct Read {
    /// When Tether read them, to ask from next time.
    pub now: Option<String>,
    pub capturing: Option<bool>,
    pub recorded: u64,
    pub oldest: Option<u64>,
    pub newest: Option<u64>,
    pub requests: Vec<Request>,
}

pub fn parse_requests(result: &Value) -> Option<Read> {
    let value = json_of(result)?;
    let requests = value.get("requests")?.as_array()?;
    Some(Read {
        now: value.get("now").and_then(Value::as_str).map(str::to_owned),
        capturing: value.get("capturing").and_then(Value::as_bool),
        recorded: value.get("recorded").and_then(Value::as_u64).unwrap_or(0),
        oldest: value.get("oldestId").and_then(Value::as_u64),
        newest: value.get("newestId").and_then(Value::as_u64),
        requests: requests.iter().filter_map(Request::parse).collect(),
    })
}

/// `now` less a little: a request's times are set by another task and may land just before the
/// read that missed it.
fn a_little_before(now: &str) -> Option<String> {
    let at = DateTime::parse_from_rfc3339(now).ok()?;
    Some(
        (at - chrono::Duration::seconds(2))
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
    )
}

/// One URLSession request an app measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metric {
    pub method: String,
    pub status: Option<u64>,
    pub endpoint: Option<String>,
    pub duration: u64,
    pub sent: u64,
    pub received: u64,
}

/// The metric a log line carries, when it is one.
pub fn metric(line: &str) -> Option<Metric> {
    let message = &line[line.find(") {")? + 2..];
    let value: Value = serde_json::from_str(message.lines().next()?).ok()?;
    let number = |key: &str| value.get(key).and_then(Value::as_u64);
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(Metric {
        method: text("method")?,
        status: number("status"),
        endpoint: text("endpoint"),
        duration: number("durationMilliseconds")?,
        sent: number("requestBytes").unwrap_or(0),
        received: number("responseBytes").unwrap_or(0),
    })
}

#[derive(Debug, Default)]
struct Metrics {
    running: bool,
    /// The log lines, merged across reads as the Reports tab merges the log.
    log: Log,
    since: Option<Instant>,
    reading: bool,
    next_read: Option<Instant>,
    failed: Option<String>,
    cursor: Cursor,
    /// Changes at Clear and Start, so that a read made before is not mixed in.
    generation: u32,
}

impl Metrics {
    /// Newest first.
    fn all(&self) -> Vec<Metric> {
        self.log
            .entries
            .iter()
            .rev()
            .filter_map(|entry| metric(&entry.raw))
            .collect()
    }
}

/// One request open.
#[derive(Debug)]
struct Detail {
    id: u64,
    request: Request,
    value: Option<Value>,
    failed: Option<String>,
    /// The response side rather than the request's.
    response: bool,
}

#[derive(Debug, Default)]
enum View {
    #[default]
    List,
    Detail,
    Conditions,
    /// Tether's account of what to set up on the device.
    Setup,
}

/// An action running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    Start,
    Stop,
    Clear,
    Export,
    Conditions,
}

impl Doing {
    fn title(self) -> &'static str {
        match self {
            Self::Start => "Starting capture",
            Self::Stop => "Stopping capture",
            Self::Clear => "Clearing",
            Self::Export => "Exporting",
            Self::Conditions => "Changing conditions",
        }
    }
}

#[derive(Default)]
pub struct Network {
    /// The source the person chose; the Mac's choice until then.
    picked: Option<Source>,
    /// The source shown at the last `due`, for the deadline.
    showing: Option<Source>,
    status: Option<Status>,
    status_asked: bool,
    /// Why there is no status: capture is not available for this device.
    unsupported: Option<String>,
    /// By id, oldest first.
    requests: Vec<Request>,
    /// The request chosen; none follows the newest.
    chosen: Option<u64>,
    cursor: Cursor,
    filter: Field,
    show: Show,
    paused: bool,
    reading: bool,
    next_read: Option<Instant>,
    /// Where the next read starts, from the last one.
    after: Option<String>,
    generation: u32,
    view: View,
    detail: Option<Detail>,
    page: Page,
    busy: Option<(Doing, Instant)>,
    /// Why the last action or read failed, or what it said that is worth keeping.
    note: Option<String>,
    metrics: Metrics,
    /// Lines above the list at the last draw, for clicks, and the requests it showed.
    header: usize,
    fits: usize,
}

fn has_proxy(context: &Context) -> bool {
    context.has("network_status") && context.has("network_requests")
}

/// App metrics come from the log of an iOS simulator.
fn has_metrics(context: &Context) -> bool {
    context.has("read_logs")
        && context.row.is_some_and(|row| {
            row.kind.eq_ignore_ascii_case("simulator") && row.platform.eq_ignore_ascii_case("ios")
        })
}

impl Network {
    fn source(&self, context: &Context) -> Source {
        match (has_metrics(context), has_proxy(context)) {
            (true, true) => self.picked.unwrap_or(Source::Metrics),
            (true, false) => Source::Metrics,
            (false, _) => Source::Proxy,
        }
    }

    fn capturing(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.capturing)
    }

    fn read_status(&mut self, effects: &mut Effects) {
        let mut arguments = Map::new();
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(STATUS, "network_status", arguments));
        self.status_asked = true;
    }

    fn read_list(&mut self, effects: &mut Effects) {
        let mut arguments = Map::new();
        arguments.insert("format".into(), json!("json"));
        arguments.insert("limit".into(), json!(READ_LIMIT));
        if let Some(after) = &self.after {
            arguments.insert("changed_after".into(), json!(after));
        }
        effects.call(Ask::read(
            LIST + self.generation * 16,
            "network_requests",
            arguments,
        ));
        self.reading = true;
    }

    /// Reads the list again from the start.
    fn start_list_again(&mut self) {
        self.requests.clear();
        self.chosen = None;
        self.after = None;
        self.generation += 1;
        self.reading = false;
    }

    fn take_read(&mut self, read: Read) {
        if let (Some(status), Some(capturing)) = (self.status.as_mut(), read.capturing) {
            status.capturing = capturing;
        }
        // Cleared elsewhere, or a capture numbered from the start again.
        let last = self.requests.last().map(|request| request.id);
        if read.recorded == 0 || (read.newest < last && read.newest.is_some()) {
            let again = read.recorded != 0;
            self.requests.clear();
            self.chosen = None;
            if again {
                self.after = None;
                return;
            }
        }
        if let Some(oldest) = read.oldest {
            self.requests.retain(|request| request.id >= oldest);
        }
        for request in read.requests {
            match self.requests.binary_search_by_key(&request.id, |r| r.id) {
                Ok(at) => self.requests[at] = request,
                Err(at) => self.requests.insert(at, request),
            }
        }
        let extra = self.requests.len().saturating_sub(MOST_KEPT);
        self.requests.drain(..extra);
        self.after = read.now.as_deref().and_then(a_little_before);
    }

    /// The requests the filters let through, by place.
    fn matching(&self) -> Vec<usize> {
        (0..self.requests.len())
            .filter(|&index| {
                let request = &self.requests[index];
                let status = match self.show {
                    Show::All => true,
                    Show::Errors => request.failed(),
                    Show::Class(class) => request.status.is_some_and(|s| s / 100 == class),
                };
                status
                    && self.filter.matches(&format!(
                        "{} {} {}",
                        request.method,
                        request.url,
                        request.status.map(|s| s.to_string()).unwrap_or_default()
                    ))
            })
            .collect()
    }

    /// Where the chosen request is among those matching.
    fn position(&self, matching: &[usize]) -> usize {
        self.chosen
            .and_then(|id| matching.iter().position(|&i| self.requests[i].id == id))
            .unwrap_or(matching.len().saturating_sub(1))
    }

    fn current(&self) -> Option<&Request> {
        if let (View::Detail, Some(detail)) = (&self.view, &self.detail) {
            return Some(&detail.request);
        }
        let matching = self.matching();
        matching
            .get(self.position(&matching))
            .map(|&index| &self.requests[index])
    }

    fn move_by(&mut self, by: isize) {
        let matching = self.matching();
        if matching.is_empty() {
            return;
        }
        let at = self
            .position(&matching)
            .saturating_add_signed(by)
            .min(matching.len() - 1);
        // At the newest, follow what comes.
        self.chosen = (at + 1 < matching.len()).then(|| self.requests[matching[at]].id);
    }

    fn open(&mut self, context: &Context, effects: &mut Effects) {
        let Some(request) = self.current().cloned() else {
            return;
        };
        if !context.has("network_request") {
            effects.say("This Tether does not offer network_request.");
            return;
        }
        self.read_detail(request.id, effects);
        self.detail = Some(Detail {
            id: request.id,
            request,
            value: None,
            failed: None,
            response: true,
        });
        self.view = View::Detail;
        self.page.reset();
    }

    fn read_detail(&mut self, id: u64, effects: &mut Effects) {
        let mut arguments = Map::new();
        arguments.insert("id".into(), json!(id));
        arguments.insert("body".into(), json!("both"));
        arguments.insert("max_body_bytes".into(), json!(BODY_BYTES));
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(DETAIL, "network_request", arguments));
    }

    fn copy_curl(&mut self, context: &Context, effects: &mut Effects) {
        let Some(id) = self.current().map(|request| request.id) else {
            return;
        };
        if !context.has("network_request") {
            effects.say("This Tether does not offer network_request.");
            return;
        }
        let mut arguments = Map::new();
        arguments.insert("id".into(), json!(id));
        arguments.insert("body".into(), json!("none"));
        arguments.insert("curl".into(), json!(true));
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(CURL, "network_request", arguments));
    }

    /// Makes one of the calls that change something, when none runs.
    fn act(
        &mut self,
        doing: Doing,
        tool: &'static str,
        arguments: Map<String, Value>,
        context: &Context,
        effects: &mut Effects,
    ) {
        if let Some((running, _)) = self.busy {
            effects.say(format!("{} is still going.", running.title()));
            return;
        }
        if !context.has(tool) {
            effects.say(format!("This Tether does not offer {tool}."));
            return;
        }
        self.busy = Some((doing, context.now));
        self.note = None;
        effects.call(Ask::act(ACTION, tool, arguments));
    }

    fn toggle_capture(&mut self, context: &Context, effects: &mut Effects) {
        if self.capturing() {
            self.act(Doing::Stop, "network_stop", Map::new(), context, effects);
        } else {
            self.act(Doing::Start, "network_start", Map::new(), context, effects);
        }
    }

    fn set_conditions(
        &mut self,
        arguments: Map<String, Value>,
        context: &Context,
        effects: &mut Effects,
    ) {
        if !self.capturing() {
            effects.say("Start capture first: conditions apply to traffic through the proxy.");
            return;
        }
        self.act(
            Doing::Conditions,
            "network_set_conditions",
            arguments,
            context,
            effects,
        );
    }

    fn ask_preset(&mut self, effects: &mut Effects) {
        let Some(status) = &self.status else { return };
        let mut choices = vec![('0', "Off".to_owned(), PRESET)];
        for (index, (_, title)) in status.presets.iter().enumerate().take(8) {
            let key = char::from(b'1' + index as u8);
            choices.push((key, title.clone(), PRESET + 1 + index as u32));
        }
        effects.ui = Some(Ui::Menu {
            title: "Conditions".into(),
            choices,
        });
    }

    fn ask_field(&mut self, id: u32, effects: &mut Effects) {
        let now = self.status.as_ref().and_then(|s| s.conditions.as_ref());
        let number = |value: u64| match value {
            0 => String::new(),
            value => value.to_string(),
        };
        let (label, text) = match id {
            LATENCY => ("Latency (ms)", now.map(|c| number(c.latency_ms))),
            DOWNLOAD => (
                "Download (kbit/s, empty for no limit)",
                now.map(|c| number(c.download_kbps)),
            ),
            UPLOAD => (
                "Upload (kbit/s, empty for no limit)",
                now.map(|c| number(c.upload_kbps)),
            ),
            FAILURE => ("Failure Rate (%)", now.map(|c| number(c.failure_percent))),
            _ => (
                "Hosts (spaces between, empty for all)",
                now.map(|c| c.hosts.join(" ")),
            ),
        };
        effects.ui = Some(Ui::Prompt {
            label: label.into(),
            text: text.unwrap_or_default(),
            id,
        });
    }

    /// The conditions with one field changed to what was typed.
    fn change_field(&mut self, id: u32, text: &str, context: &Context, effects: &mut Effects) {
        let mut now = self
            .status
            .as_ref()
            .and_then(|s| s.conditions.clone())
            .unwrap_or_default();
        if id == HOSTS {
            now.hosts = text
                .split([' ', ','])
                .filter(|host| !host.is_empty())
                .map(str::to_owned)
                .collect();
        } else {
            let text = text.trim();
            let Ok(value) = (if text.is_empty() {
                Ok(0)
            } else {
                text.parse::<u64>()
            }) else {
                effects.say(format!("{text} is not a whole number."));
                return;
            };
            match id {
                LATENCY => now.latency_ms = value,
                DOWNLOAD => now.download_kbps = value,
                UPLOAD => now.upload_kbps = value,
                _ => now.failure_percent = value,
            }
            now.offline = false;
        }
        let mut arguments = Map::new();
        arguments.insert("latency_ms".into(), json!(now.latency_ms));
        arguments.insert("download_kbps".into(), json!(now.download_kbps));
        arguments.insert("upload_kbps".into(), json!(now.upload_kbps));
        arguments.insert("failure_percent".into(), json!(now.failure_percent));
        arguments.insert("offline".into(), json!(now.offline));
        arguments.insert("hosts".into(), json!(now.hosts));
        self.set_conditions(arguments, context, effects);
    }

    fn read_metrics(&mut self, effects: &mut Effects) {
        let mut arguments = Map::new();
        arguments.insert("subsystem".into(), json!(SUBSYSTEM));
        arguments.insert("level".into(), json!("debug"));
        arguments.insert("limit".into(), json!(1000));
        let mut ask = Ask::read(
            METRICS + self.metrics.generation * 16,
            "read_logs",
            arguments,
        );
        ask.since = self.metrics.since.map(|since| (since, OVERLAP));
        effects.call(ask);
        self.metrics.reading = true;
    }

    fn metrics_key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        let count = self.metrics.all().len();
        let page = self.fits.max(1);
        if self.metrics.cursor.key(key, count, page) {
            return true;
        }
        match key {
            Key::Char('s') => {
                let metrics = &mut self.metrics;
                metrics.running = !metrics.running;
                metrics.failed = None;
                if metrics.running {
                    // From now on, as the Mac records from Start Capture.
                    metrics.generation += 1;
                    metrics.since = Some(context.now);
                    metrics.reading = false;
                    metrics.next_read = Some(context.now + POLL);
                }
            }
            Key::Char('c') => {
                self.metrics.log.clear();
                self.metrics.cursor = Cursor::default();
                self.metrics.generation += 1;
                self.metrics.since = Some(context.now);
                self.metrics.reading = false;
            }
            Key::Control('r') if self.metrics.running && !self.metrics.reading => {
                self.read_metrics(effects);
            }
            Key::Control('r') => {}
            _ => return false,
        }
        true
    }

    fn list_key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        let page = self.fits.max(1) as isize;
        match key {
            Key::Up | Key::Char('k') => self.move_by(-1),
            Key::Down | Key::Char('j') => self.move_by(1),
            Key::PageUp => self.move_by(-page),
            Key::PageDown => self.move_by(page),
            Key::Home => self.move_by(-(MOST_KEPT as isize)),
            Key::End | Key::Char('G' | 'F') => self.chosen = None,
            Key::Enter => self.open(context, effects),
            Key::Char('s') => self.toggle_capture(context, effects),
            Key::Char(' ') => {
                self.paused = !self.paused;
                if !self.paused {
                    self.next_read = None;
                }
            }
            Key::Char('/') => self.filter.editing = true,
            Key::Char('e') => {
                self.show = if self.show == Show::Errors {
                    Show::All
                } else {
                    Show::Errors
                };
                self.chosen = None;
            }
            Key::Char('f') => {
                effects.ui = Some(Ui::Menu {
                    title: "Show".into(),
                    choices: Show::ALL
                        .iter()
                        .enumerate()
                        .map(|(i, (key, _, title))| (*key, (*title).to_owned(), SHOW + i as u32))
                        .collect(),
                });
            }
            Key::Escape if !self.filter.text.is_empty() || self.show != Show::All => {
                self.filter = Field::default();
                self.show = Show::All;
            }
            Key::Char('c') => self.act(Doing::Clear, "network_clear", Map::new(), context, effects),
            Key::Char('x') => {
                effects.ui = Some(Ui::Prompt {
                    label: "Export HAR to (empty for Downloads)".into(),
                    text: String::new(),
                    id: EXPORT,
                });
            }
            Key::Char('n') => {
                self.view = View::Conditions;
                self.page.reset();
            }
            Key::Char('h') if self.status.as_ref().is_some_and(|s| !s.text.is_empty()) => {
                self.view = View::Setup;
                self.page.reset();
            }
            Key::Control('r') => {
                self.note = None;
                self.after = None;
                self.read_status(effects);
            }
            _ => return false,
        }
        true
    }

    fn proxy_key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        if self.filter.editing {
            if self.filter.key(key) {
                self.chosen = None;
            }
            return true;
        }
        // Keys that work on the request, in the list and in its detail.
        match (&self.view, key) {
            (View::List | View::Detail, Key::Char('u')) => {
                if let Some(request) = self.current() {
                    effects.copy = Some((request.url.clone(), "The URL".into()));
                }
                return true;
            }
            (View::List | View::Detail, Key::Char('y')) => {
                self.copy_curl(context, effects);
                return true;
            }
            _ => {}
        }
        match self.view {
            View::List => self.list_key(key, context, effects),
            View::Detail => {
                match key {
                    Key::Escape | Key::Backspace => {
                        self.view = View::List;
                        self.detail = None;
                    }
                    Key::Left | Key::Right | Key::Char('<' | '>') => {
                        if let Some(detail) = self.detail.as_mut() {
                            detail.response = !detail.response;
                        }
                    }
                    Key::Control('r') => {
                        if let Some(id) = self.detail.as_ref().map(|d| d.id) {
                            self.read_detail(id, effects);
                        }
                    }
                    Key::Enter => {
                        if let Some(action) = self.page.chosen() {
                            self.press(action, context, effects);
                        }
                    }
                    key => return self.page.key(key),
                }
                true
            }
            View::Conditions | View::Setup => {
                match key {
                    Key::Escape | Key::Backspace => self.view = View::List,
                    Key::Enter => {
                        if let Some(action) = self.page.chosen() {
                            self.press(action, context, effects);
                        }
                    }
                    Key::Control('r') => self.read_status(effects),
                    key => return self.page.key(key),
                }
                true
            }
        }
    }

    /// A chosen line of a page was pressed.
    fn press(&mut self, action: u32, context: &Context, effects: &mut Effects) {
        match action {
            BACK => {
                self.view = View::List;
                self.detail = None;
            }
            PART => {
                if let Some(detail) = self.detail.as_mut() {
                    detail.response = !detail.response;
                }
            }
            CONDITIONS => self.ask_preset(effects),
            field if field >= FIELD => {
                if self.capturing() {
                    self.ask_field(field - FIELD, effects);
                } else {
                    self.set_conditions(Map::new(), context, effects);
                }
            }
            _ => {}
        }
    }

    /// The row of sources, when there are two.
    fn sources(&self, source: Source, width: usize) -> String {
        let mut bar = String::new();
        let mut plain = 0;
        for (which, title) in [(Source::Metrics, "App Metrics"), (Source::Proxy, "Proxy")] {
            let text = format!(" {title} ");
            plain += text.chars().count();
            let style = if which == source { "7" } else { "2" };
            bar.push_str(&format!("\x1b[{style}m{text}\x1b[0m"));
        }
        if plain <= width {
            format!("{bar}{}", " ".repeat(width - plain))
        } else {
            let title = if source == Source::Metrics {
                "App Metrics"
            } else {
                "Proxy"
            };
            fit_text(&format!(" ‹ {title} ›"), width)
        }
    }

    fn draw_metrics(&mut self, width: usize, rows: usize, focused: bool, lines: &mut Vec<String>) {
        let all = self.metrics.all();
        let state = if self.metrics.running {
            " ● Capturing"
        } else {
            " Not capturing"
        };
        lines.push(status_line(state, &plural(all.len()), width));
        if let Some(failed) = &self.metrics.failed {
            lines.extend(
                table::wrap(failed, width.saturating_sub(2))
                    .iter()
                    .map(|l| format!("\x1b[31m{}\x1b[0m", fit_text(&format!(" {l}"), width))),
            );
        }
        self.header = lines.len();
        if all.is_empty() {
            let (title, text) = if self.metrics.running {
                (
                    "Waiting for Requests",
                    "Completed requests appear here as your app makes them.",
                )
            } else {
                (
                    "App Metrics",
                    "Capture URLSession metrics from Debug simulator apps that use \
                     TetherNetworkMetrics. Press s to Start Capture.",
                )
            };
            lines.push(format!(
                "\x1b[1m{}\x1b[0m",
                fit_text(&format!(" {title}"), width)
            ));
            lines.extend(
                table::wrap(text, width.saturating_sub(2))
                    .iter()
                    .map(|l| dim(&format!(" {l}"), width)),
            );
            return;
        }
        self.fits = (rows.saturating_sub(lines.len()) / 2).max(1);
        let range = self.metrics.cursor.window(all.len(), self.fits);
        for index in range {
            let metric = &all[index];
            let status = metric.status.map(|s| s.to_string()).unwrap_or_default();
            let style = if metric.status.is_some_and(|s| s >= 400) {
                "31"
            } else {
                "32"
            };
            let first = format!(
                "{} {}",
                clean(&metric.method),
                clean(metric.endpoint.as_deref().unwrap_or(""))
            );
            let sizes = format!(
                "     ↑ {}  ↓ {}",
                bytes(metric.sent),
                bytes(metric.received)
            );
            row_lines(
                lines,
                (&status, style),
                &first,
                &duration(metric.duration),
                &sizes,
                "",
                width,
                (index == self.metrics.cursor.selected).then_some(focused),
            );
        }
    }

    fn draw_list(
        &mut self,
        width: usize,
        rows: usize,
        focused: bool,
        context: &Context,
        lines: &mut Vec<String>,
    ) {
        if let Some(why) = self.unsupported.clone() {
            lines.extend(paragraph(&why, width, ""));
            return;
        }
        let Some(status) = self.status.clone() else {
            lines.push(dim(" Reading the capture's state…", width));
            return;
        };
        let note = self.note.clone();
        let busy = self.busy.map(|(doing, since)| {
            format!(
                "{}… {} s",
                doing.title(),
                context.now.saturating_duration_since(since).as_secs()
            )
        });
        let footer: Vec<String> = match (&busy, &note) {
            (Some(busy), _) => vec![dim(&format!(" {busy}"), width)],
            (None, Some(note)) => {
                let mut wrapped = paragraph(note, width, "33");
                wrapped.truncate(rows / 3 + 1);
                wrapped
            }
            _ => Vec::new(),
        };
        if !status.capturing && self.requests.is_empty() {
            lines.push(format!(
                "\x1b[1m{}\x1b[0m",
                fit_text(" Network Capture", width)
            ));
            lines.extend(paragraph(&description(&status, context), width, "2"));
            lines.push(fit_text(" s  Start Capture", width));
            lines.extend(footer);
            return;
        }
        let matching = self.matching();
        let state = if !status.capturing {
            " Not capturing".to_owned()
        } else if self.paused {
            " Paused".to_owned()
        } else if let Some(conditions) = &status.conditions {
            format!(" ● Capturing · {}", conditions.label)
        } else {
            " ● Capturing".to_owned()
        };
        let count = if matching.len() == self.requests.len() {
            plural(self.requests.len())
        } else {
            format!("{} of {}", matching.len(), self.requests.len())
        };
        lines.push(status_line(&state, &count, width));
        if self.show != Show::All {
            lines.push(dim(&format!(" Show: {}", self.show.title()), width));
        }
        if let Some(line) = self.filter.line("Filter", width) {
            lines.push(line);
        }
        if status.capturing {
            if let Some(step) = &status.certificate_step {
                lines.extend(paragraph(step, width, "33"));
            }
            if !status.manual && !context.is_android() && !status.seen_traffic {
                lines.extend(paragraph(
                    "If an app’s traffic is missing, try relaunching it.",
                    width,
                    "2",
                ));
            }
        }
        self.header = lines.len();
        if matching.is_empty() {
            let (title, text) = if !self.requests.is_empty() {
                (
                    "No Results",
                    if self.show == Show::Errors && self.filter.text.is_empty() {
                        "No request failed.".to_owned()
                    } else {
                        "No request matches the filter.".to_owned()
                    },
                )
            } else if status.capturing {
                (
                    "Waiting for Requests",
                    if self.paused {
                        "The list is paused.".to_owned()
                    } else {
                        format!("Requests appear here as {} makes them.", context.name())
                    },
                )
            } else {
                ("No Requests", String::new())
            };
            lines.push(format!(
                "\x1b[1m{}\x1b[0m",
                fit_text(&format!(" {title}"), width)
            ));
            if !text.is_empty() {
                lines.extend(paragraph(&text, width, "2"));
            }
            lines.extend(footer);
            return;
        }
        let room = rows.saturating_sub(lines.len() + footer.len());
        self.fits = (room / 2).max(1);
        self.cursor.selected = self.position(&matching);
        let range = self.cursor.window(matching.len(), self.fits);
        for at in range {
            let request = &self.requests[matching[at]];
            let (badge, style) = request.badge();
            let slowed = if request.conditions.is_some() {
                "◷ "
            } else {
                ""
            };
            let first = format!("{} {}", clean(&request.method), clean(&request.host));
            let time = request.duration.map(duration).unwrap_or_default();
            let path = if request.tunnel {
                "     Not decrypted".to_owned()
            } else {
                format!("     {}", clean(&request.path))
            };
            let size = if request.tunnel || request.state == "pending" {
                String::new()
            } else {
                bytes(request.response_size)
            };
            row_lines(
                lines,
                (&badge, style),
                &first,
                &format!("{slowed}{time}"),
                &path,
                &size,
                width,
                (at == self.cursor.selected).then_some(focused),
            );
        }
        lines.extend(footer);
    }

    fn detail_lines(&self, width: usize) -> Vec<Line> {
        let Some(detail) = &self.detail else {
            return Vec::new();
        };
        let request = &detail.request;
        let mut lines = vec![Line::styled(" ‹ Requests", "1").on(BACK)];
        let outcome = match (request.status, request.state.as_str()) {
            (_, "failed") => "Failed".to_owned(),
            _ if request.tunnel => "Encrypted, not read".to_owned(),
            (Some(status), _) => format!("{status} {}", reason(status)),
            _ => "Pending".to_owned(),
        };
        let color = if request.failed() { "1;31" } else { "1" };
        lines.push(Line::styled(
            format!(" {}  {outcome}", request.method),
            color,
        ));
        lines.extend(Line::paragraph(&request.url, 1, width, ""));
        if let Some(error) = &request.error {
            lines.extend(Line::paragraph(error, 1, width, "31"));
        }
        let time = |at: DateTime<Utc>| at.with_timezone(&Local).format("%H:%M:%S%.3f").to_string();
        let facts = [
            ("Duration", request.duration.map(duration)),
            ("To Response", request.to_response.map(duration)),
            ("Request", Some(bytes(request.request_size))),
            ("Response", Some(bytes(request.response_size))),
            ("Protocol", request.version.clone()),
            ("Started", request.started.map(time)),
        ];
        for (label, value) in facts {
            if let Some(value) = value {
                lines.push(Line::labelled(label, value));
            }
        }
        if let Some(conditions) = &request.conditions {
            lines.extend(Line::paragraph(
                &format!("◷ Conditions: {conditions}"),
                1,
                width,
                "33",
            ));
        }
        if request.tunnel {
            lines.extend(Line::paragraph(
                "Tether passed this encrypted connection through without reading it. The device \
                 doesn’t trust Tether’s certificate yet, the app pins its own certificate, or the \
                 host is excluded from capture.",
                1,
                width,
                "33",
            ));
            return lines;
        }
        lines.push(Line::blank());
        let (ask, answer) = if detail.response {
            (" Request ", "[Response]")
        } else {
            ("[Request]", " Response ")
        };
        lines.push(Line::styled(format!(" {ask} {answer}"), "1").on(PART));
        let Some(value) = &detail.value else {
            let text = detail.failed.as_deref().unwrap_or("Reading the request…");
            lines.extend(Line::paragraph(text, 1, width, "2"));
            return lines;
        };
        let (headers, body) = if detail.response {
            ("responseHeaders", "responseBody")
        } else {
            ("requestHeaders", "requestBody")
        };
        lines.push(Line::heading("Headers"));
        let headers = value.get(headers).and_then(Value::as_array);
        for header in headers.into_iter().flatten() {
            let text = |key: &str| header.get(key).and_then(Value::as_str).unwrap_or_default();
            lines.extend(Line::paragraph(
                &format!("{}: {}", text("name"), text("value")),
                1,
                width,
                "",
            ));
        }
        if headers.is_none_or(Vec::is_empty) {
            lines.push(Line::dim(" No headers"));
        }
        lines.push(Line::heading("Body"));
        lines.extend(body_lines(value.get(body), request, detail.response, width));
        lines
    }

    fn condition_lines(&self, width: usize) -> Vec<Line> {
        let mut lines = vec![
            Line::styled(" ‹ Requests", "1").on(BACK),
            Line::heading("Network Conditions"),
        ];
        let now = self.status.as_ref().and_then(|s| s.conditions.as_ref());
        let limit = |value: u64| match value {
            0 => "No limit".to_owned(),
            value => format!("{value} kbit/s"),
        };
        lines.push(
            Line::labelled("Conditions", now.map_or("Off", |c| c.label.as_str())).on(CONDITIONS),
        );
        let fields = [
            (
                LATENCY,
                "Latency",
                format!("{} ms", now.map_or(0, |c| c.latency_ms)),
            ),
            (
                DOWNLOAD,
                "Download",
                limit(now.map_or(0, |c| c.download_kbps)),
            ),
            (UPLOAD, "Upload", limit(now.map_or(0, |c| c.upload_kbps))),
            (
                FAILURE,
                "Failure Rate",
                format!("{} %", now.map_or(0, |c| c.failure_percent)),
            ),
            (
                HOSTS,
                "Hosts",
                now.filter(|c| !c.hosts.is_empty())
                    .map_or_else(|| "All hosts".to_owned(), |c| c.hosts.join(", ")),
            ),
        ];
        for (id, label, value) in fields {
            lines.push(Line::labelled(label, value).on(FIELD + id));
        }
        lines.push(Line::blank());
        let note = if self.capturing() {
            "Applies only to this device’s traffic through Tether’s proxy, until capture stops. \
             Requests it slows or fails are marked with ◷."
        } else {
            "Start capture first: conditions apply to traffic through Tether’s proxy."
        };
        lines.extend(Line::paragraph(note, 1, width, "2"));
        if let Some(text) = &self.note {
            lines.extend(Line::paragraph(text, 1, width, "33"));
        }
        lines
    }
}

/// A request's two lines: its mark, what it was and how long it took, then `second` and `size`.
#[allow(clippy::too_many_arguments)]
fn row_lines(
    lines: &mut Vec<String>,
    badge: (&str, &str),
    first: &str,
    time: &str,
    second: &str,
    size: &str,
    width: usize,
    chosen: Option<bool>,
) {
    let mark = fit_text(&format!(" {}", badge.0), 5.min(width));
    let right = |text: &str| {
        if text.is_empty() || text.chars().count() + 12 > width {
            String::new()
        } else {
            format!(" {text} ")
        }
    };
    let (time, size) = (right(time), right(size));
    let room = width.saturating_sub(mark.chars().count() + time.chars().count());
    let second_room = width.saturating_sub(size.chars().count());
    let first = fit_text(first, room);
    let second = fit_text(second, second_room);
    match chosen {
        Some(focused) => {
            lines.push(selected(&format!("{mark}{first}{time}"), width, focused));
            lines.push(selected(&format!("{second}{size}"), width, focused));
        }
        None => {
            lines.push(format!(
                "\x1b[{}m{mark}\x1b[0m{first}\x1b[2m{time}\x1b[0m",
                badge.1
            ));
            lines.push(format!("\x1b[2m{second}{size}\x1b[0m"));
        }
    }
}

/// The state on the left and the count on the right.
fn status_line(state: &str, count: &str, width: usize) -> String {
    let count = format!("{count} ");
    let room = width.saturating_sub(count.chars().count());
    format!("\x1b[2m{}{count}\x1b[0m", fit_text(state, room))
}

fn plural(count: usize) -> String {
    match count {
        1 => "1 request".into(),
        count => format!("{count} requests"),
    }
}

fn paragraph(text: &str, width: usize, style: &str) -> Vec<String> {
    table::wrap(text, width.saturating_sub(2))
        .iter()
        .map(|line| {
            format!(
                "\x1b[{style}m{}\x1b[0m",
                fit_text(&format!(" {line}"), width)
            )
        })
        .collect()
}

/// What capturing does on this device, as the Mac says before the first capture.
fn description(status: &Status, context: &Context) -> String {
    let physical = context
        .row
        .is_some_and(|row| row.kind.eq_ignore_ascii_case("physical"));
    let name = context.name();
    if status.manual {
        return format!(
            "Records the HTTP and HTTPS requests apps on {name} make, once you point its Wi-Fi at \
             a proxy on this Mac."
        );
    }
    match (context.is_android(), physical) {
        (true, true) => format!(
            "Records the HTTP and HTTPS requests apps on {name} make, tunneled over ADB reverse to \
             a proxy on this Mac while capturing. Tether copies its certificate to Downloads so \
             you can trust it as a user CA."
        ),
        (true, false) => format!(
            "Records the HTTP and HTTPS requests apps on {name} make, through a proxy on this Mac \
             that Android’s proxy setting points to while capturing. Tether adds its certificate \
             to the emulator’s system certificates when the system image allows it, so HTTPS is \
             read in apps that trust them."
        ),
        _ => format!(
            "Records the HTTP and HTTPS requests apps on {name} make, through a proxy on this Mac."
        ),
    }
}

/// The reason phrase of the common status codes.
fn reason(status: u64) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// A body as the detail shows it: its text, JSON indented, and what was left out.
fn body_lines(body: Option<&Value>, request: &Request, response: bool, width: usize) -> Vec<Line> {
    let Some(body) = body.filter(|body| body.is_object()) else {
        return vec![Line::dim(match (response, request.state.as_str()) {
            (true, "pending" | "receiving") => " Waiting for the response…",
            (true, "failed") => " No response",
            _ => " No body",
        })];
    };
    let number = |key: &str| body.get(key).and_then(Value::as_u64).unwrap_or(0);
    let flag = |key: &str| body.get(key).and_then(Value::as_bool).unwrap_or(false);
    let media = body
        .get("mediaType")
        .and_then(Value::as_str)
        .unwrap_or("unknown type");
    let size = number("size");
    let mut lines = vec![Line::dim(format!(" {media} · {}", bytes(size)))];
    let text = body.get("text").and_then(Value::as_str);
    match body.get("kind").and_then(Value::as_str) {
        Some("empty") => return vec![Line::dim(" No body")],
        Some("image") => lines.push(Line::dim(" An image; the terminal shows none here.")),
        _ => match text {
            Some(text) => {
                let pretty = (media.ends_with("json") && !flag("cut"))
                    .then(|| serde_json::from_str::<Value>(text).ok())
                    .flatten()
                    .and_then(|value| serde_json::to_string_pretty(&value).ok());
                let mut shown = Line::paragraph(pretty.as_deref().unwrap_or(text), 1, width, "");
                let more = shown.len().saturating_sub(BODY_LINES);
                shown.truncate(BODY_LINES);
                lines.extend(shown);
                if more > 0 {
                    lines.push(Line::dim(format!(" … {more} more lines not shown")));
                }
                if flag("cut") {
                    lines.push(Line::dim(format!(
                        " Showing the first {} of {}.",
                        bytes(number("shownBytes")),
                        bytes(size)
                    )));
                }
            }
            None => lines.push(Line::dim(" Binary; not shown.")),
        },
    }
    if flag("captureTruncated") {
        lines.push(Line::dim(format!(
            " Only the first {} were captured.",
            bytes(size)
        )));
    }
    lines
}

impl Tab for Network {
    fn title(&self) -> &'static str {
        "Network"
    }

    fn short(&self) -> &'static str {
        "Network"
    }

    fn unavailable(&self, context: &Context) -> Option<String> {
        if !has_proxy(context) && !has_metrics(context) {
            return Some("This Tether does not record network traffic (network_status).".into());
        }
        context.is_off().then(|| {
            format!(
                "{} is not running: start it to see its network traffic.",
                context.name()
            )
        })
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn due(&mut self, context: &Context, effects: &mut Effects) {
        let source = self.source(context);
        self.showing = Some(source);
        match source {
            Source::Proxy => {
                if !self.status_asked {
                    self.read_status(effects);
                } else if self.capturing()
                    && !self.paused
                    && !self.reading
                    && self.next_read.is_none_or(|due| context.now >= due)
                {
                    self.read_list(effects);
                }
            }
            Source::Metrics => {
                if self.metrics.running
                    && !self.metrics.reading
                    && self.metrics.next_read.is_none_or(|due| context.now >= due)
                {
                    self.read_metrics(effects);
                }
            }
        }
    }

    fn deadline(&self) -> Option<Instant> {
        // The clock of an action running.
        let clock = self.busy.map(|(_, since)| {
            let elapsed = since.elapsed();
            since + Duration::from_secs(elapsed.as_secs() + 1)
        });
        let read = match self.showing {
            Some(Source::Proxy) if self.capturing() && !self.paused && !self.reading => {
                self.next_read
            }
            Some(Source::Metrics) if self.metrics.running && !self.metrics.reading => {
                self.metrics.next_read
            }
            _ => None,
        };
        [clock, read].into_iter().flatten().min()
    }

    fn sent(&mut self, tag: u32, at: Instant) {
        if tag == METRICS + self.metrics.generation * 16 {
            self.metrics.since = Some(at);
        }
    }

    fn answer(&mut self, tag: u32, answer: Answer, context: &Context, effects: &mut Effects) {
        match tag % 16 {
            STATUS => match result_of(answer) {
                Ok(result) => match parse_status(&result) {
                    Some(status) => {
                        self.unsupported = None;
                        let read = status.capturing || status.recorded > 0;
                        self.status = Some(status);
                        if read && !self.reading && context.has("network_requests") {
                            self.read_list(effects);
                        } else if !read {
                            self.start_list_again();
                        }
                    }
                    None => self.unsupported = Some(all_text(&result)),
                },
                // Capture is not to be had here: the tool says why.
                Err(text) => self.unsupported = Some(text),
            },
            LIST => {
                if tag != LIST + self.generation * 16 {
                    return;
                }
                self.reading = false;
                self.next_read = Some(context.now + POLL);
                match result_of(answer) {
                    Ok(result) => match parse_requests(&result) {
                        Some(read) => self.take_read(read),
                        None => self.note = Some(all_text(&result)),
                    },
                    Err(text) => self.note = Some(text),
                }
            }
            DETAIL => {
                let Some(detail) = self.detail.as_mut() else {
                    return;
                };
                match result_of(answer) {
                    Ok(result) => match json_of(&result) {
                        Some(value) => {
                            if let Some(request) = Request::parse(&value) {
                                if request.id != detail.id {
                                    return;
                                }
                                detail.request = request;
                            }
                            detail.failed = None;
                            detail.value = Some(value);
                        }
                        None => detail.failed = Some(all_text(&result)),
                    },
                    Err(text) => detail.failed = Some(text),
                }
            }
            CURL => match result_of(answer) {
                Ok(result) => {
                    match json_of(&result).and_then(|v| v.get("curl")?.as_str().map(str::to_owned))
                    {
                        Some(curl) => effects.copy = Some((curl, "The cURL command".into())),
                        None => effects.say("Tether sent no cURL command for this request."),
                    }
                }
                Err(text) => effects.say(text),
            },
            ACTION => {
                let Some((doing, _)) = self.busy.take() else {
                    return;
                };
                match result_of(answer) {
                    Ok(result) => {
                        let text = all_text(&result);
                        if let Some(line) = text.lines().next() {
                            effects.say(line);
                        }
                        match doing {
                            Doing::Clear => self.start_list_again(),
                            // The whole message: the path it was saved to.
                            Doing::Export => self.note = Some(text),
                            Doing::Start => {
                                self.start_list_again();
                                self.paused = false;
                            }
                            Doing::Stop | Doing::Conditions => {}
                        }
                        self.status_asked = false;
                    }
                    Err(text) => {
                        effects.say(table::clean(text.lines().next().unwrap_or_default()));
                        self.note = Some(text);
                        self.status_asked = false;
                    }
                }
            }
            METRICS => {
                if tag != METRICS + self.metrics.generation * 16 {
                    return;
                }
                self.metrics.reading = false;
                self.metrics.next_read = Some(context.now + POLL);
                match result_of(answer) {
                    Ok(result) => {
                        self.metrics.failed = None;
                        self.metrics.log.merge(parse_logs(&all_text(&result)));
                        while self.metrics.log.entries.len() > MOST_METRICS {
                            self.metrics.log.entries.pop_front();
                        }
                    }
                    Err(text) => self.metrics.failed = Some(text),
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        let source = self.source(context);
        let typing = source == Source::Proxy && self.filter.editing;
        let listing = source == Source::Metrics || matches!(self.view, View::List);
        if !typing
            && listing
            && matches!(key, Key::Char('<' | '>') | Key::Left | Key::Right)
            && has_metrics(context)
            && has_proxy(context)
        {
            self.picked = Some(match source {
                Source::Metrics => Source::Proxy,
                Source::Proxy => Source::Metrics,
            });
            return true;
        }
        match source {
            Source::Metrics => self.metrics_key(key, context, effects),
            Source::Proxy => self.proxy_key(key, context, effects),
        }
    }

    fn paste(&mut self, text: &str, context: &Context, _: &mut Effects) -> bool {
        if self.source(context) == Source::Proxy && self.filter.editing {
            self.filter.paste(text);
            self.chosen = None;
            return true;
        }
        false
    }

    fn click(&mut self, line: usize, context: &Context, effects: &mut Effects) {
        let both = has_metrics(context) && has_proxy(context);
        let source = self.source(context);
        if both && line == 0 {
            self.picked = Some(match source {
                Source::Metrics => Source::Proxy,
                Source::Proxy => Source::Metrics,
            });
            return;
        }
        let line_in = line.saturating_sub(usize::from(both));
        if source == Source::Proxy && !matches!(self.view, View::List) {
            if let Some(action) = self.page.click(line_in) {
                self.press(action, context, effects);
            }
            return;
        }
        let Some(below) = line.checked_sub(self.header) else {
            return;
        };
        match source {
            Source::Metrics => {
                let index = self.metrics.cursor.top + below / 2;
                if index < self.metrics.all().len() {
                    self.metrics.cursor.selected = index;
                }
            }
            Source::Proxy => {
                let matching = self.matching();
                let index = self.cursor.top + below / 2;
                if index >= matching.len() {
                    return;
                }
                if index == self.position(&matching) {
                    self.open(context, effects);
                } else {
                    let id = self.requests[matching[index]].id;
                    self.chosen = Some(id);
                }
            }
        }
    }

    fn scroll(&mut self, by: isize) {
        match self.showing {
            Some(Source::Metrics) => {
                let count = self.metrics.all().len();
                self.metrics.cursor.move_by(by, count);
            }
            _ if matches!(self.view, View::List) => self.move_by(by),
            _ => self.page.scroll(by),
        }
    }

    fn chosen(&mut self, id: u32, text: Option<String>, context: &Context, effects: &mut Effects) {
        if id == EXPORT {
            let Some(text) = text else { return };
            let mut arguments = Map::new();
            let path = text.trim();
            if !path.is_empty() {
                arguments.insert("path".into(), json!(crate::commands::absolute(path)));
            }
            self.act(
                Doing::Export,
                "network_export_har",
                arguments,
                context,
                effects,
            );
        } else if (LATENCY..=HOSTS).contains(&id) {
            if let Some(text) = text {
                self.change_field(id, &text, context, effects);
            }
        } else if id >= SHOW {
            if let Some((_, show, _)) = Show::ALL.get((id - SHOW) as usize) {
                self.show = *show;
                self.chosen = None;
            }
        } else if id >= PRESET {
            let preset = match (id - PRESET) as usize {
                0 => "off".to_owned(),
                index => {
                    let presets = self.status.as_ref().map(|s| &s.presets);
                    match presets.and_then(|p| p.get(index - 1)) {
                        Some((preset, _)) => preset.clone(),
                        None => return,
                    }
                }
            };
            let mut arguments = Map::new();
            arguments.insert("preset".into(), json!(preset));
            self.set_conditions(arguments, context, effects);
        }
    }

    fn draw(&mut self, width: usize, rows: usize, focused: bool, context: &Context) -> Vec<String> {
        let source = self.source(context);
        self.showing = Some(source);
        let mut lines = Vec::new();
        if has_metrics(context) && has_proxy(context) {
            lines.push(self.sources(source, width));
        }
        match source {
            Source::Metrics => self.draw_metrics(width, rows, focused, &mut lines),
            Source::Proxy => {
                let room = rows.saturating_sub(lines.len());
                let page = match self.view {
                    View::List => None,
                    View::Detail => Some(self.detail_lines(width)),
                    View::Conditions => Some(self.condition_lines(width)),
                    View::Setup => {
                        let mut page = vec![
                            Line::styled(" ‹ Requests", "1").on(BACK),
                            Line::heading("Phone Setup"),
                        ];
                        if let Some(status) = &self.status {
                            page.extend(Line::paragraph(&status.text, 1, width, ""));
                        }
                        Some(page)
                    }
                };
                match page {
                    Some(page) => lines.extend(self.page.render(&page, width, room, focused)),
                    None => self.draw_list(width, rows, focused, context, &mut lines),
                }
            }
        }
        lines.truncate(rows);
        lines
    }

    fn hint(&self, context: &Context) -> String {
        let source = self.source(context);
        let sources = if has_metrics(context) && has_proxy(context) {
            "< > source · "
        } else {
            ""
        };
        if source == Source::Metrics {
            let capture = if self.metrics.running {
                "Stop"
            } else {
                "Start"
            };
            return format!("{sources}s {capture} Capture · c Clear · ^R read");
        }
        if self.filter.editing {
            return "type to filter · Return keeps it · Esc clears it".into();
        }
        match self.view {
            View::Detail => {
                "< > Request/Response · u URL · y cURL · arrows scroll · Esc back".into()
            }
            View::Conditions => "Return changes · Esc back".into(),
            View::Setup => "arrows scroll · Esc back".into(),
            View::List => {
                let capture = if self.capturing() { "Stop" } else { "Start" };
                let setup = if self.status.as_ref().is_some_and(|s| s.manual) {
                    " · h Phone Setup"
                } else {
                    ""
                };
                format!(
                    "{sources}s {capture} · Return opens · / filter · e errors · f status · \
                     Space pause · n conditions · u URL · y cURL · x Export HAR · c Clear{setup}"
                )
            }
        }
    }

    fn editing(&self) -> bool {
        self.filter.editing
    }
}

#[cfg(test)]
mod tests {
    use super::super::calls::tests::text;
    use super::super::tests::context;
    use super::super::{Mirror, strip};
    use super::*;
    use crate::watch::Meta;
    use crate::watch::sidebar::Row;

    fn tools() -> Vec<String> {
        [
            "network_start",
            "network_stop",
            "network_status",
            "network_requests",
            "network_request",
            "network_clear",
            "network_export_har",
            "network_set_conditions",
            "read_logs",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn row(kind: &str, platform: &str) -> Row {
        Row {
            id: "00000000-0000-0000-0000-00000000A001".into(),
            name: "Test iPhone".into(),
            kind: kind.into(),
            platform: platform.into(),
            os: "26".into(),
            state: "booted".into(),
            reason: None,
        }
    }

    fn status(capturing: bool, recorded: u64, conditions: Value) -> Value {
        text(
            &json!({
                "capturing": capturing, "routing": "automatic", "android": false,
                "proxyHost": "127.0.0.1", "proxyPort": 9090, "certificateTrust": "trusted",
                "seenTraffic": false, "certificateStep": null, "conditions": conditions,
                "presets": [{"id": "wifi", "title": "Wi-Fi"}, {"id": "3g", "title": "3G"}],
                "recorded": recorded, "text": "Capture is on."
            })
            .to_string(),
            false,
        )
    }

    fn request(id: u64, status: Option<u64>, state: &str, path: &str) -> Value {
        json!({
            "id": id, "kind": "http", "state": state,
            "error": (state == "failed").then_some("Connection refused"),
            "method": "GET", "url": format!("http://example.com{path}"),
            "host": "example.com", "path": path, "status": status, "httpVersion": "HTTP/1.1",
            "mediaType": "application/json", "requestBodySize": 0, "responseBodySize": 4200,
            "startedAt": "2026-12-03T02:14:50.000Z", "timeToResponseMs": 40, "durationMs": 45,
            "conditions": null
        })
    }

    fn list(requests: &[Value], recorded: u64, capturing: bool) -> Value {
        let ids: Vec<u64> = requests.iter().filter_map(|r| r["id"].as_u64()).collect();
        text(
            &json!({
                "now": "2026-12-03T02:15:00.000Z", "recorded": recorded,
                "oldestId": (recorded > 0).then_some(1),
                "newestId": ids.iter().max(), "matching": requests.len(),
                "capturing": capturing, "requests": requests
            })
            .to_string(),
            false,
        )
    }

    fn drawn(tab: &mut Network, width: usize, rows: usize, context: &Context) -> Vec<String> {
        tab.draw(width, rows, true, context)
            .iter()
            .map(|line| {
                let line = strip(line);
                assert_eq!(line.chars().count(), width, "{line:?}");
                line.trim_end().to_owned()
            })
            .collect()
    }

    fn has(lines: &[String], text: &str) -> bool {
        lines.iter().any(|line| line.contains(text))
    }

    /// A proxy tab with a running capture and three requests.
    fn captured(context: &Context, effects: &mut Effects) -> Network {
        let mut tab = Network::default();
        tab.due(context, effects);
        let ask = effects.calls.remove(0);
        tab.answer(
            ask.tag,
            Answer::Done(status(true, 3, Value::Null)),
            context,
            effects,
        );
        let ask = effects.calls.remove(0);
        let requests = [
            request(1, Some(200), "completed", "/notes"),
            request(2, Some(404), "completed", "/missing"),
            request(3, None, "failed", "/down"),
        ];
        tab.answer(
            ask.tag,
            Answer::Done(list(&requests, 3, true)),
            context,
            effects,
        );
        tab
    }

    #[test]
    fn capture_that_is_off_offers_to_start_and_says_what_it_does() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("physical", "iOS");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut tab = Network::default();
        let mut effects = Effects::default();
        tab.due(&context, &mut effects);
        tab.due(&context, &mut effects);
        assert_eq!(effects.calls.len(), 1);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.tool, "network_status");
        assert_eq!(ask.arguments["format"], json!("json"));
        tab.answer(
            ask.tag,
            Answer::Done(status(false, 0, Value::Null)),
            &context,
            &mut effects,
        );
        assert!(effects.calls.is_empty());
        let lines = drawn(&mut tab, 60, 20, &context);
        assert!(has(&lines, "Network Capture"), "{lines:?}");
        assert!(has(&lines, "s  Start Capture"), "{lines:?}");
        assert!(
            !has(&lines, "App Metrics"),
            "a phone has no metrics: {lines:?}"
        );
        assert_eq!(tab.deadline(), None);
        tab.key(Key::Char('s'), &context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!((ask.tool, ask.read), ("network_start", false));
        assert!(has(&drawn(&mut tab, 60, 20, &context), "Starting capture…"));
        // One action at a time.
        tab.key(Key::Char('s'), &context, &mut effects);
        assert!(effects.calls.is_empty());
        tab.answer(
            ask.tag,
            Answer::Failed("Tether could not listen on a port.".into()),
            &context,
            &mut effects,
        );
        assert!(has(&drawn(&mut tab, 60, 20, &context), "could not listen"));
    }

    #[test]
    fn a_device_without_capture_says_why_and_missing_tools_say_so() {
        let (meta, mirror) = (Meta::default(), Mirror::default());
        let none = Vec::new();
        let why = Network::default().unavailable(&context(None, &meta, &mirror, &none));
        assert!(why.unwrap().contains("network_status"));
        let tools = tools();
        let row = row("simulator", "watchOS");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut tab = Network::default();
        let mut effects = Effects::default();
        tab.due(&context, &mut effects);
        let ask = effects.calls.remove(0);
        tab.answer(
            ask.tag,
            Answer::Failed("Network capture is not available for watchOS simulators.".into()),
            &context,
            &mut effects,
        );
        assert!(has(&drawn(&mut tab, 40, 10, &context), "not available for"));
    }

    #[test]
    fn requests_are_listed_followed_and_filtered() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("emulator", "android");
        let mut context = context(Some(&row), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = captured(&context, &mut effects);
        let lines = drawn(&mut tab, 47, 20, &context);
        assert!(lines[0].starts_with(" ● Capturing"), "{lines:?}");
        assert!(lines[0].ends_with("3 requests"), "{lines:?}");
        assert!(has(&lines, " 200 GET example.com"), "{lines:?}");
        assert!(has(&lines, " ✕   GET example.com"), "{lines:?}");
        assert!(has(&lines, "/missing"), "{lines:?}");
        assert!(has(&lines, "4.2 KB") && has(&lines, "45 ms"), "{lines:?}");
        // Read again on the log's beat, only what changed.
        assert_eq!(tab.deadline(), Some(context.now + POLL));
        context.now += POLL;
        tab.due(&context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(
            ask.arguments["changed_after"],
            json!("2026-12-03T02:14:58.000Z")
        );
        tab.answer(
            ask.tag,
            Answer::Done(list(&[request(4, Some(201), "completed", "/new")], 4, true)),
            &context,
            &mut effects,
        );
        assert_eq!(tab.requests.len(), 4);
        assert_eq!(tab.current().unwrap().id, 4);
        // Back one: it stays chosen as more come.
        tab.key(Key::Up, &context, &mut effects);
        assert_eq!(tab.current().unwrap().id, 3);
        tab.key(Key::Char('e'), &context, &mut effects);
        let lines = drawn(&mut tab, 47, 20, &context);
        assert!(lines[0].ends_with("2 of 4"), "{lines:?}");
        assert!(has(&lines, "Show: Errors Only"), "{lines:?}");
        tab.key(Key::Char('f'), &context, &mut effects);
        assert!(matches!(effects.ui.take(), Some(Ui::Menu { .. })));
        tab.chosen(SHOW + 2, None, &context, &mut effects);
        assert_eq!(tab.matching().len(), 2, "200 and 201");
        tab.key(Key::Char('/'), &context, &mut effects);
        assert!(tab.editing());
        tab.paste("nothing-like-this", &context, &mut effects);
        assert!(has(
            &drawn(&mut tab, 47, 20, &context),
            "No request matches the filter."
        ));
        tab.key(Key::Escape, &context, &mut effects);
        tab.key(Key::Escape, &context, &mut effects);
        assert_eq!(tab.matching().len(), 4);
        // Paused: nothing is read.
        tab.key(Key::Char(' '), &context, &mut effects);
        context.now += POLL * 3;
        tab.due(&context, &mut effects);
        assert!(effects.calls.is_empty());
        assert!(has(&drawn(&mut tab, 47, 20, &context), "Paused"));
    }

    #[test]
    fn the_kept_requests_are_bounded_and_follow_a_clear() {
        let mut tab = Network::default();
        let requests: Vec<Request> = (1..=MOST_KEPT as u64 + 20)
            .map(|id| Request {
                id,
                ..Request::default()
            })
            .collect();
        tab.take_read(Read {
            recorded: 520,
            oldest: Some(1),
            newest: Some(520),
            requests,
            ..Read::default()
        });
        assert_eq!(tab.requests.len(), MOST_KEPT);
        assert_eq!(tab.requests[0].id, 21);
        tab.take_read(Read::default());
        assert!(tab.requests.is_empty());
    }

    #[test]
    fn a_request_opens_on_its_headers_body_and_timings() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("emulator", "android");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = captured(&context, &mut effects);
        tab.key(Key::Home, &context, &mut effects);
        tab.key(Key::Enter, &context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.arguments["id"], json!(1));
        assert_eq!(ask.arguments["body"], json!("both"));
        assert_eq!(ask.arguments["max_body_bytes"], json!(8192));
        let mut value = request(1, Some(200), "completed", "/notes");
        value["requestHeaders"] = json!([{"name": "Accept", "value": "*/*"}]);
        value["responseHeaders"] = json!([{"name": "Content-Type", "value": "application/json"}]);
        value["requestBody"] = Value::Null;
        value["responseBody"] = json!({"size": 20000, "mediaType": "application/json",
            "captureTruncated": false, "kind": "text", "shownBytes": 8192, "cut": true,
            "text": "{\"title\":\"Shopping\"}"});
        tab.answer(
            ask.tag,
            Answer::Done(text(&value.to_string(), false)),
            &context,
            &mut effects,
        );
        let lines = drawn(&mut tab, 50, 40, &context);
        for expected in [
            "‹ Requests",
            "GET  200 OK",
            "http://example.com/notes",
            "Duration       45 ms",
            "To Response    40 ms",
            "Protocol       HTTP/1.1",
            "[Response]",
            "Content-Type: application/json",
            "{\"title\":\"Shopping\"}",
            "Showing the first 8.2 KB of 20 KB.",
        ] {
            assert!(has(&lines, expected), "{expected}: {lines:?}");
        }
        tab.key(Key::Char('<'), &context, &mut effects);
        let lines = drawn(&mut tab, 50, 40, &context);
        assert!(
            has(&lines, "Accept: */*") && has(&lines, "No body"),
            "{lines:?}"
        );
        // The URL and the command go to the terminal's clipboard.
        tab.key(Key::Char('u'), &context, &mut effects);
        assert_eq!(effects.copy.take().unwrap().0, "http://example.com/notes");
        tab.key(Key::Char('y'), &context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.arguments["curl"], json!(true));
        let curl = json!({"curl": "curl 'http://example.com/notes'"}).to_string();
        tab.answer(
            ask.tag,
            Answer::Done(text(&curl, false)),
            &context,
            &mut effects,
        );
        assert_eq!(
            effects.copy.take().unwrap(),
            (
                "curl 'http://example.com/notes'".to_owned(),
                "The cURL command".to_owned()
            )
        );
        tab.key(Key::Escape, &context, &mut effects);
        assert!(matches!(tab.view, View::List));
    }

    #[test]
    fn a_tunnel_and_a_failed_request_say_what_happened() {
        let mut tab = Network::default();
        let request = Request {
            id: 7,
            tunnel: true,
            method: "CONNECT".into(),
            url: "example.com:443".into(),
            ..Request::default()
        };
        tab.detail = Some(Detail {
            id: 7,
            request,
            value: None,
            failed: None,
            response: true,
        });
        let text: String = tab
            .detail_lines(60)
            .iter()
            .map(|l| l.text.clone())
            .collect();
        assert!(text.contains("Encrypted, not read"), "{text}");
        assert!(text.contains("without reading it"), "{text}");
    }

    #[test]
    fn export_clear_and_conditions_ask_and_call_the_tools() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("emulator", "android");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = captured(&context, &mut effects);
        tab.key(Key::Char('x'), &context, &mut effects);
        assert!(matches!(
            effects.ui.take(),
            Some(Ui::Prompt { id: EXPORT, .. })
        ));
        tab.chosen(
            EXPORT,
            Some("/Users/someone/a.har".into()),
            &context,
            &mut effects,
        );
        let ask = effects.calls.remove(0);
        assert_eq!(ask.tool, "network_export_har");
        assert_eq!(ask.arguments["path"], json!("/Users/someone/a.har"));
        tab.answer(
            ask.tag,
            Answer::Done(text("Saved 3 requests to /Users/someone/a.har.", false)),
            &context,
            &mut effects,
        );
        assert!(has(&drawn(&mut tab, 60, 30, &context), "Saved 3 requests"));
        // Without a path, the tool's own folder.
        tab.chosen(EXPORT, Some(String::new()), &context, &mut effects);
        assert!(effects.calls.pop().unwrap().arguments.is_empty());
        tab.busy = None;
        tab.key(Key::Char('n'), &context, &mut effects);
        let lines = drawn(&mut tab, 50, 20, &context);
        assert!(has(&lines, "Network Conditions"), "{lines:?}");
        assert!(has(&lines, "Conditions     Off"), "{lines:?}");
        assert!(has(&lines, "Download       No limit"), "{lines:?}");
        tab.key(Key::Enter, &context, &mut effects);
        // The first line chosen leads back; the next is the preset.
        assert!(matches!(tab.view, View::List));
        tab.key(Key::Char('n'), &context, &mut effects);
        drawn(&mut tab, 50, 20, &context);
        tab.key(Key::Down, &context, &mut effects);
        tab.key(Key::Enter, &context, &mut effects);
        let Some(Ui::Menu { choices, .. }) = effects.ui.take() else {
            panic!("a menu of presets");
        };
        assert_eq!(choices[2], ('2', "3G".to_owned(), PRESET + 2));
        tab.chosen(PRESET + 2, None, &context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.tool, "network_set_conditions");
        assert_eq!(ask.arguments["preset"], json!("3g"));
        tab.answer(
            ask.tag,
            Answer::Done(text("Applied.", false)),
            &context,
            &mut effects,
        );
        // A field of its own keeps the others.
        tab.status = parse_status(&status(
            true,
            3,
            json!({"label": "3G", "latencyMs": 200, "downloadKbps": 750, "uploadKbps": 250,
                   "failurePercent": 0, "offline": false, "hosts": []}),
        ));
        tab.chosen(FAILURE, Some("10".into()), &context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.arguments["latency_ms"], json!(200));
        assert_eq!(ask.arguments["failure_percent"], json!(10));
        tab.busy = None;
        tab.chosen(LATENCY, Some("soon".into()), &context, &mut effects);
        assert!(effects.calls.is_empty());
        assert_eq!(effects.say.as_deref(), Some("soon is not a whole number."));
    }

    #[test]
    fn an_ios_simulator_opens_on_app_metrics_read_from_start_capture() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("simulator", "iOS");
        let mut context = context(Some(&row), &meta, &mirror, &tools);
        let mut tab = Network::default();
        let mut effects = Effects::default();
        tab.due(&context, &mut effects);
        assert!(effects.calls.is_empty());
        let lines = drawn(&mut tab, 50, 20, &context);
        assert!(lines[0].contains("App Metrics") && lines[0].contains("Proxy"));
        assert!(has(&lines, "TetherNetworkMetrics"), "{lines:?}");
        tab.key(Key::Char('s'), &context, &mut effects);
        context.now += POLL;
        tab.due(&context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.tool, "read_logs");
        assert_eq!(ask.arguments["subsystem"], json!(SUBSYSTEM));
        assert!(ask.since.is_some());
        let line = format!(
            "2026-12-03T02:14:50.000Z debug NotesDemo[42] ({SUBSYSTEM}/request) {}",
            json!({"method": "POST", "status": 500, "durationMilliseconds": 1240,
                   "requestBytes": 512, "responseBytes": 4200, "endpoint": "save-note"})
        );
        tab.answer(
            ask.tag,
            Answer::Done(text(&line, false)),
            &context,
            &mut effects,
        );
        let lines = drawn(&mut tab, 50, 20, &context);
        assert!(has(&lines, "500 POST save-note"), "{lines:?}");
        assert!(
            has(&lines, "1.24 s") && has(&lines, "↑ 512 B  ↓ 4.2 KB"),
            "{lines:?}"
        );
        tab.key(Key::Char('c'), &context, &mut effects);
        assert!(tab.metrics.all().is_empty());
        // The other source is the proxy.
        tab.key(Key::Char('>'), &context, &mut effects);
        tab.due(&context, &mut effects);
        assert_eq!(effects.calls.remove(0).tool, "network_status");
    }
}
