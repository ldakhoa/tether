//! Network capture: a device's HTTP and HTTPS traffic, recorded by a proxy Tether runs on this
//! Mac, for the `network_*` tools.
//!
//! The host (Swift's `NetworkCaptureService`, see `TetherCore/Network.swift`) runs the proxy
//! and keeps the records; this module holds what the tools need from it, in plain data. The
//! tools in `tools::network` filter, format and explain what the host recorded.
//!
//! HTTPS is read by answering with certificates signed by a root certificate Tether creates on
//! this Mac. A device has to trust that root and has to send its traffic to the proxy: Tether
//! does both for simulators ([`NetworkRouting::Automatic`]); for phones a person does
//! ([`NetworkRouting::Manual`]).

use std::fmt;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;

// MARK: Requests

/// One header line. Names are lowercase, as HTTP/2 sends them. Repeats of a name are kept, in
/// the order sent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkHeader {
    pub name: String,
    pub value: String,
}

impl NetworkHeader {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetworkKind {
    /// A request Tether read.
    Http,
    /// A connection upgraded to WebSocket. The handshake is recorded, the messages are not.
    WebSocket,
    /// An encrypted connection Tether did not read. Only the host is known: `method` is
    /// "CONNECT" and `url` is "https://host:port". Either the device refused Tether's
    /// certificate (not trusted yet, or the app pins its own), which is recorded as
    /// [`NetworkState::Failed`], or the connection was passed through untouched (an excluded
    /// host, or one known to pin), which ends as [`NetworkState::Completed`].
    Tunnel,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NetworkState {
    /// Sent; no response yet.
    Pending,
    /// The response headers arrived; the body is still coming.
    Receiving,
    Completed,
    /// One sentence saying what went wrong, e.g. "The server closed the connection."
    Failed(String),
}

/// One request a device made and the response to it, as far as it has got. Bodies are fetched
/// separately ([`NetworkHost::body`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkRequest {
    /// Unique within the host, increasing in the order requests started.
    pub id: u64,
    pub device_id: String,
    pub kind: NetworkKind,
    pub state: NetworkState,
    pub method: String,
    /// The absolute URL, e.g. "https://api.example.com/v1/items?page=2".
    pub url: String,
    /// The server's name without the port, e.g. "api.example.com".
    pub host: String,
    /// "HTTP/1.1" or "HTTP/2", when known.
    pub http_version: Option<String>,
    pub request_headers: Vec<NetworkHeader>,
    /// Bytes of request body as sent, 0 without one.
    pub request_body_size: u64,
    /// `None` until the response headers arrive.
    pub status: Option<u16>,
    pub response_headers: Vec<NetworkHeader>,
    /// Bytes of response body received so far, as sent (before any decompression).
    pub response_body_size: u64,
    pub started_at: SystemTime,
    /// When the response headers arrived.
    pub responded_at: Option<SystemTime>,
    /// When the exchange ended, well or badly.
    pub finished_at: Option<SystemTime>,
}

impl NetworkRequest {
    /// A pending HTTP request with no headers or bodies.
    pub fn new(
        id: u64,
        device_id: impl Into<String>,
        method: impl Into<String>,
        url: impl Into<String>,
        host: impl Into<String>,
        started_at: SystemTime,
    ) -> Self {
        Self {
            id,
            device_id: device_id.into(),
            kind: NetworkKind::Http,
            state: NetworkState::Pending,
            method: method.into(),
            url: url.into(),
            host: host.into(),
            http_version: None,
            request_headers: Vec::new(),
            request_body_size: 0,
            status: None,
            response_headers: Vec::new(),
            response_body_size: 0,
            started_at,
            responded_at: None,
            finished_at: None,
        }
    }

    /// Path and query, e.g. "/v1/items?page=2". "/" when the URL has neither.
    pub fn path_and_query(&self) -> String {
        let Some((_, after_scheme)) = self.url.split_once("://") else {
            return self.url.clone();
        };
        match after_scheme.find(['/', '?']) {
            None => "/".into(),
            Some(index) => {
                let rest = &after_scheme[index..];
                if rest.starts_with('?') {
                    format!("/{rest}")
                } else {
                    rest.to_owned()
                }
            }
        }
    }

    /// From start to finish, once finished.
    pub fn duration(&self) -> Option<Duration> {
        self.finished_at.map(|end| since(self.started_at, end))
    }

    /// From start to the response headers, once they arrived.
    pub fn time_to_response(&self) -> Option<Duration> {
        self.responded_at.map(|end| since(self.started_at, end))
    }

    /// The first value of a response header, matched without regard to case.
    pub fn response_header(&self, name: &str) -> Option<&str> {
        header(&self.response_headers, name)
    }

    /// The first value of a request header, matched without regard to case.
    pub fn request_header(&self, name: &str) -> Option<&str> {
        header(&self.request_headers, name)
    }

    /// The response's media type without parameters, lowercased, e.g. "application/json".
    pub fn response_media_type(&self) -> Option<String> {
        self.response_header("content-type").map(media_type)
    }

    /// True for a failed exchange and for a 4xx or 5xx response.
    pub fn is_error(&self) -> bool {
        matches!(self.state, NetworkState::Failed(_)) || self.status.unwrap_or(0) >= 400
    }
}

fn since(start: SystemTime, end: SystemTime) -> Duration {
    end.duration_since(start).unwrap_or_default()
}

fn header<'a>(headers: &'a [NetworkHeader], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

/// A Content-Type value without parameters, trimmed and lowercased.
pub fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetworkBodyPart {
    Request,
    Response,
}

impl NetworkBodyPart {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkBody {
    /// The body with any content encoding (gzip, deflate, br, zstd) removed.
    pub data: Vec<u8>,
    /// True when the body was larger than the capture limit and `data` is only its beginning.
    pub is_truncated: bool,
    /// The Content-Type header as sent, e.g. "application/json; charset=utf-8".
    pub content_type: Option<String>,
}

impl NetworkBody {
    pub fn new(data: impl Into<Vec<u8>>, content_type: Option<&str>) -> Self {
        Self {
            data: data.into(),
            is_truncated: false,
            content_type: content_type.map(str::to_owned),
        }
    }
}

// MARK: Capture status

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetworkRouting {
    /// Tether puts the device on the proxy and trusts the certificate itself (simulators).
    Automatic,
    /// A person sets the proxy and trusts the certificate on the device.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CertificateTrust {
    /// No HTTPS connection seen since capture started.
    Unknown,
    /// At least one HTTPS connection was read.
    Trusted,
    /// The device refused Tether's certificate every time so far.
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkCaptureStatus {
    pub device_id: String,
    pub is_capturing: bool,
    pub routing: NetworkRouting,
    /// This Mac as the device reaches it, while capturing: "127.0.0.1" for a simulator, the
    /// Mac's address on the local network for a phone.
    pub proxy_host: Option<String>,
    pub proxy_port: Option<u16>,
    /// Where the device downloads Tether's root certificate while capturing, e.g.
    /// "http://192.168.1.20:9090/". `None` with automatic routing.
    pub certificate_download_url: Option<String>,
    /// True once the device has sent anything through the proxy since capture started.
    pub has_seen_traffic: bool,
    /// True once the device has fetched the root certificate from `certificate_download_url`
    /// since capture started. It says nothing about whether the certificate was then installed.
    pub has_downloaded_certificate: bool,
    pub certificate_trust: CertificateTrust,
}

impl NetworkCaptureStatus {
    /// Not capturing, with manual routing, as the host reports a device nobody started yet.
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            is_capturing: false,
            routing: NetworkRouting::Manual,
            proxy_host: None,
            proxy_port: None,
            certificate_download_url: None,
            has_seen_traffic: false,
            has_downloaded_certificate: false,
            certificate_trust: CertificateTrust::Unknown,
        }
    }
}

// MARK: Host

/// Why a host call failed. The message is written for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    /// Capture is not possible on this device, e.g. no proxy port could be opened.
    Unsupported(String),
    /// The request is no longer recorded.
    NotFound(String),
    Failed(String),
    Cancelled,
}

impl fmt::Display for NetworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(message) | Self::NotFound(message) | Self::Failed(message) => {
                f.write_str(message)
            }
            Self::Cancelled => f.write_str("Cancelled."),
        }
    }
}

impl std::error::Error for NetworkError {}

pub type NetworkResult<T> = Result<T, NetworkError>;

/// Records devices' traffic. Each device has its own proxy, so a request belongs to the device
/// whose proxy it arrived on.
#[async_trait]
pub trait NetworkHost: Send + Sync {
    async fn status(&self, device_id: &str) -> NetworkResult<NetworkCaptureStatus>;
    /// Starts the device's proxy and, for a simulator, puts the device on it. Does nothing when
    /// the device is already being captured.
    async fn start_capture(&self, device_id: &str) -> NetworkResult<NetworkCaptureStatus>;
    /// Stops the proxy and, with automatic routing, takes the device off it. What was recorded
    /// stays until [`clear`](Self::clear).
    async fn stop_capture(&self, device_id: &str) -> NetworkResult<()>;
    /// Everything recorded for the device, oldest first.
    async fn requests(&self, device_id: &str) -> NetworkResult<Vec<NetworkRequest>>;
    /// `None` when the request has no such body (or is no longer recorded).
    async fn body(
        &self,
        request_id: u64,
        part: NetworkBodyPart,
    ) -> NetworkResult<Option<NetworkBody>>;
    async fn clear(&self, device_id: &str) -> NetworkResult<()>;
    /// The device's requests as a HAR 1.2 file. With `request_ids`, only those.
    async fn export_har(
        &self,
        device_id: &str,
        request_ids: Option<Vec<u64>>,
    ) -> NetworkResult<Vec<u8>>;
    /// A `curl` command that repeats the request.
    async fn curl_command(&self, request_id: u64) -> NetworkResult<String>;
}

#[cfg(any(test, feature = "testing"))]
pub mod fake {
    //! A scripted [`NetworkHost`].

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct State {
        statuses: HashMap<String, NetworkCaptureStatus>,
        requests: Vec<NetworkRequest>,
        bodies: HashMap<(u64, NetworkBodyPart), NetworkBody>,
        failure: Option<NetworkError>,
        calls: Vec<String>,
        exports: Vec<(String, Option<Vec<u64>>)>,
    }

    #[derive(Default)]
    pub struct FakeNetworkHost {
        state: Mutex<State>,
    }

    impl FakeNetworkHost {
        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|p| p.into_inner())
        }

        /// What `status` reports for the status's device, until the next start or stop.
        pub fn set_status(&self, status: NetworkCaptureStatus) {
            self.state()
                .statuses
                .insert(status.device_id.clone(), status);
        }

        /// Records a request (for the device in `request.device_id`), after those already added.
        pub fn add_request(&self, request: NetworkRequest) {
            self.state().requests.push(request);
        }

        pub fn set_body(&self, request_id: u64, part: NetworkBodyPart, body: NetworkBody) {
            self.state().bodies.insert((request_id, part), body);
        }

        /// Every call fails with `error` until cleared with `None`.
        pub fn fail(&self, error: Option<NetworkError>) {
            self.state().failure = error;
        }

        /// Every call made, oldest first: "status DEVICE", "start DEVICE", "stop DEVICE",
        /// "requests DEVICE", "body ID part", "clear DEVICE", "export DEVICE", "curl ID".
        pub fn calls(&self) -> Vec<String> {
            self.state().calls.clone()
        }

        /// The `export_har` calls: device and the request ids asked for.
        pub fn exports(&self) -> Vec<(String, Option<Vec<u64>>)> {
            self.state().exports.clone()
        }

        fn enter(&self, call: String) -> NetworkResult<()> {
            let mut state = self.state();
            state.calls.push(call);
            match state.failure.clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        fn status_of(state: &State, device_id: &str) -> NetworkCaptureStatus {
            state
                .statuses
                .get(device_id)
                .cloned()
                .unwrap_or_else(|| NetworkCaptureStatus::new(device_id))
        }
    }

    #[async_trait]
    impl NetworkHost for FakeNetworkHost {
        async fn status(&self, device_id: &str) -> NetworkResult<NetworkCaptureStatus> {
            self.enter(format!("status {device_id}"))?;
            Ok(Self::status_of(&self.state(), device_id))
        }

        async fn start_capture(&self, device_id: &str) -> NetworkResult<NetworkCaptureStatus> {
            self.enter(format!("start {device_id}"))?;
            let mut state = self.state();
            let mut status = Self::status_of(&state, device_id);
            status.is_capturing = true;
            if status.proxy_port.is_none() {
                if status.routing == NetworkRouting::Automatic {
                    status.proxy_host = Some("127.0.0.1".into());
                    status.proxy_port = Some(9091);
                } else {
                    status.proxy_host = Some("192.168.1.20".into());
                    status.proxy_port = Some(9090);
                    status.certificate_download_url = Some("http://192.168.1.20:9090/".into());
                }
            }
            state.statuses.insert(device_id.into(), status.clone());
            Ok(status)
        }

        async fn stop_capture(&self, device_id: &str) -> NetworkResult<()> {
            self.enter(format!("stop {device_id}"))?;
            let mut state = self.state();
            let mut status = Self::status_of(&state, device_id);
            status.is_capturing = false;
            state.statuses.insert(device_id.into(), status);
            Ok(())
        }

        async fn requests(&self, device_id: &str) -> NetworkResult<Vec<NetworkRequest>> {
            self.enter(format!("requests {device_id}"))?;
            Ok(self
                .state()
                .requests
                .iter()
                .filter(|r| r.device_id == device_id)
                .cloned()
                .collect())
        }

        async fn body(
            &self,
            request_id: u64,
            part: NetworkBodyPart,
        ) -> NetworkResult<Option<NetworkBody>> {
            self.enter(format!("body {request_id} {}", part.as_str()))?;
            Ok(self.state().bodies.get(&(request_id, part)).cloned())
        }

        async fn clear(&self, device_id: &str) -> NetworkResult<()> {
            self.enter(format!("clear {device_id}"))?;
            self.state().requests.retain(|r| r.device_id != device_id);
            Ok(())
        }

        async fn export_har(
            &self,
            device_id: &str,
            request_ids: Option<Vec<u64>>,
        ) -> NetworkResult<Vec<u8>> {
            self.enter(format!("export {device_id}"))?;
            let mut state = self.state();
            state
                .exports
                .push((device_id.to_owned(), request_ids.clone()));
            let entries: Vec<String> = state
                .requests
                .iter()
                .filter(|r| r.device_id == device_id)
                .filter(|r| request_ids.as_ref().is_none_or(|ids| ids.contains(&r.id)))
                .map(|r| format!("{{\"id\":{}}}", r.id))
                .collect();
            Ok(format!(
                "{{\"log\":{{\"version\":\"1.2\",\"entries\":[{}]}}}}",
                entries.join(",")
            )
            .into_bytes())
        }

        async fn curl_command(&self, request_id: u64) -> NetworkResult<String> {
            self.enter(format!("curl {request_id}"))?;
            let state = self.state();
            let request = state
                .requests
                .iter()
                .find(|r| r.id == request_id)
                .ok_or_else(|| NetworkError::NotFound(format!("No request {request_id}.")))?;
            Ok(format!("curl -X {} '{}'", request.method, request.url))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn request(url: &str) -> NetworkRequest {
        NetworkRequest::new(1, "D", "GET", url, "example.com", at(100))
    }

    #[test]
    fn path_and_query_follows_the_swift_rules() {
        assert_eq!(
            request("https://api.example.com/v1/items?page=2").path_and_query(),
            "/v1/items?page=2"
        );
        assert_eq!(request("https://example.com").path_and_query(), "/");
        assert_eq!(request("https://example.com?a=1").path_and_query(), "/?a=1");
        assert_eq!(request("https://example.com:8443/x").path_and_query(), "/x");
        assert_eq!(request("not a url").path_and_query(), "not a url");
    }

    #[test]
    fn timings_headers_and_errors() {
        let mut r = request("https://example.com/");
        assert_eq!((r.duration(), r.time_to_response()), (None, None));
        r.responded_at = Some(at(101));
        r.finished_at = Some(at(103));
        assert_eq!(r.time_to_response(), Some(Duration::from_secs(1)));
        assert_eq!(r.duration(), Some(Duration::from_secs(3)));

        r.response_headers = vec![
            NetworkHeader::new("content-type", "Application/JSON; charset=utf-8"),
            NetworkHeader::new("set-cookie", "a=1"),
            NetworkHeader::new("set-cookie", "b=2"),
        ];
        assert_eq!(r.response_header("Set-Cookie"), Some("a=1"));
        assert_eq!(r.response_media_type().as_deref(), Some("application/json"));
        assert_eq!(r.request_header("accept"), None);

        assert!(!r.is_error());
        r.status = Some(404);
        assert!(r.is_error());
        r.status = Some(200);
        r.state = NetworkState::Failed("The server closed the connection.".into());
        assert!(r.is_error());
    }
}
