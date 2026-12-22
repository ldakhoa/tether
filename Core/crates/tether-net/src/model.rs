//! What the engine records and reports: requests, bodies, events and capture status.

use std::time::SystemTime;

use crate::conditions::Conditions;

/// One header line. Order and repeats are kept as received; names are lowercase.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl Header {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// What sort of exchange a request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestKind {
    /// A request the proxy read.
    Http,
    /// A connection upgraded to WebSocket. The handshake is recorded, the messages are not.
    WebSocket,
    /// A connection passed through unread: the device refused Tether's certificate, the app pins
    /// its own, the host is on the pass-through list, or the traffic is not HTTP. `method` is
    /// "CONNECT", `url` is "https://host:port", and the body sizes count the bytes each way.
    Tunnel,
}

impl RequestKind {
    /// The name the Swift side uses: "http", "webSocket" or "tunnel".
    pub fn as_str(self) -> &'static str {
        match self {
            RequestKind::Http => "http",
            RequestKind::WebSocket => "webSocket",
            RequestKind::Tunnel => "tunnel",
        }
    }
}

/// How far a request has got.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RequestState {
    /// Sent; no response yet.
    Pending,
    /// The response headers arrived; the body is still coming.
    Receiving,
    Completed,
    /// One sentence saying what went wrong, e.g. "The server closed the connection."
    Failed(String),
}

impl RequestState {
    /// True once the exchange has ended, well or badly.
    pub fn is_finished(&self) -> bool {
        matches!(self, RequestState::Completed | RequestState::Failed(_))
    }
}

/// One request a device made and the response to it, as far as it has got. Bodies are fetched
/// separately ([`crate::Engine::body`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// Unique within the engine, increasing in the order requests started.
    pub id: u64,
    pub device_id: String,
    pub kind: RequestKind,
    pub state: RequestState,
    pub method: String,
    /// The absolute URL, e.g. `https://api.example.com/v1/items?page=2`.
    pub url: String,
    /// The server's name without the port, e.g. "api.example.com".
    pub host: String,
    /// "HTTP/1.1" or "HTTP/2", when known.
    pub http_version: Option<String>,
    pub request_headers: Vec<Header>,
    /// Bytes of request body as sent, 0 without one.
    pub request_body_size: u64,
    /// None until the response headers arrive.
    pub status: Option<u16>,
    pub response_headers: Vec<Header>,
    /// Bytes of response body received so far, as sent (before any decompression).
    pub response_body_size: u64,
    pub started_at: SystemTime,
    /// When the response headers arrived (for a tunnel: when the server connection opened).
    pub responded_at: Option<SystemTime>,
    /// When the exchange ended, well or badly.
    pub finished_at: Option<SystemTime>,
    /// Set when network conditions applied to this exchange: what they were and the latency
    /// they added, e.g. "3G, +100 ms, 780 down / 330 up kbit/s". The timings include the delay.
    pub conditions: Option<String>,
}

impl Request {
    /// The first value of a request header, matched without regard to case.
    pub fn request_header(&self, name: &str) -> Option<&str> {
        find_header(&self.request_headers, name)
    }

    /// The first value of a response header, matched without regard to case.
    pub fn response_header(&self, name: &str) -> Option<&str> {
        find_header(&self.response_headers, name)
    }
}

pub(crate) fn find_header<'a>(headers: &'a [Header], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

/// Which body of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BodyPart {
    Request,
    Response,
}

/// A recorded body, ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    /// The body with any content encoding (gzip, deflate, br, zstd) removed.
    pub data: Vec<u8>,
    /// True when the body was larger than the capture limit and `data` is only its beginning.
    pub is_truncated: bool,
    /// The Content-Type header as sent, e.g. "application/json; charset=utf-8".
    pub content_type: Option<String>,
}

/// What changed in one device's capture.
#[derive(Clone, Debug, PartialEq, Eq)]
// Events go out a few times a second per request; boxing `Request` would only make them
// clumsier to match on.
#[allow(clippy::large_enum_variant)]
pub enum Event {
    /// Everything recorded so far, oldest first. Sent first to every subscriber, and again
    /// after a clear.
    Snapshot(Vec<Request>),
    /// A request started, or one already sent changed (same `id`).
    Request(Request),
    /// The engine dropped its oldest requests to stay within its limit.
    Removed(Vec<u64>),
}

/// Whether a device accepts Tether's root certificate, judged from its HTTPS handshakes since
/// capture started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CertificateTrust {
    /// No HTTPS connection seen since capture started.
    Unknown,
    /// At least one HTTPS connection was read.
    Trusted,
    /// The device refused Tether's certificate every time so far.
    Rejected,
}

impl CertificateTrust {
    /// The name the Swift side uses: "unknown", "trusted" or "rejected".
    pub fn as_str(self) -> &'static str {
        match self {
            CertificateTrust::Unknown => "unknown",
            CertificateTrust::Trusted => "trusted",
            CertificateTrust::Rejected => "rejected",
        }
    }
}

/// Which addresses a device's proxy listens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bind {
    /// 127.0.0.1 only: a simulator on this Mac.
    Loopback,
    /// 127.0.0.1 only: an emulator that is kept from this Mac's loopback. Its connections come
    /// from this Mac, and the proxy does not let them do what the emulator itself may not.
    Guest,
    /// Every interface: a phone or tablet on the local network.
    Lan,
}

/// A device's capture as it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureStatus {
    pub device_id: String,
    pub is_capturing: bool,
    /// How the listener is bound, while capturing.
    pub bind: Option<Bind>,
    /// The proxy port, while capturing.
    pub port: Option<u16>,
    /// True once the device has sent anything through the proxy since capture started.
    pub has_seen_traffic: bool,
    /// True once a client has fetched the root certificate (`/tether-ca.cer` or
    /// `/tether-ca.pem`) from this device's listener since capture started.
    pub has_downloaded_certificate: bool,
    pub certificate_trust: CertificateTrust,
    /// The network conditions applied to the device's traffic, while capturing.
    pub conditions: Option<Conditions>,
}

impl CaptureStatus {
    pub(crate) fn idle(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_owned(),
            is_capturing: false,
            bind: None,
            port: None,
            has_seen_traffic: false,
            has_downloaded_certificate: false,
            certificate_trust: CertificateTrust::Unknown,
            conditions: None,
        }
    }
}
