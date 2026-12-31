//! The `network_*` tools' host: the foreign trait Swift's `NetworkAdapter` implements over
//! `NetworkCaptureService`, and the adapter that makes it a `tether-core` `NetworkHost`.
//!
//! The records for requests, headers and bodies are the ones in [`crate::net`], which the
//! proxy engine object also uses; this module only adds the status and the conversions to the
//! `tether-core` types.

use std::io;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use tether_core::network::{
    CertificateTrust, NetworkBody, NetworkBodyPart, NetworkCaptureStatus, NetworkConditions,
    NetworkError, NetworkHeader, NetworkHost, NetworkKind, NetworkProxyCredentials, NetworkRequest,
    NetworkResult, NetworkRouting, NetworkState, RequestFacts, RequestQuery, RequestSelection,
};
use tether_net::{Request, RequestState};

use crate::net::{
    FfiNetworkBody, FfiNetworkBodyPart, FfiNetworkCertificateTrust, FfiNetworkConditions,
    FfiNetworkHeader, FfiNetworkRequest, FfiNetworkRequestKind, FfiNetworkRequestState,
};

/// Who puts the device on the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNetworkRouting {
    /// Tether does it (simulators and Android emulators).
    Automatic,
    /// A person does it on the device.
    Manual,
}

/// What a device's proxy asks for. Mirrors `NetworkProxyCredentials` in `TetherCore`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkProxyCredentials {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for FfiNetworkProxyCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The password stays out of logs.
        f.debug_struct("FfiNetworkProxyCredentials")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// A device's capture. Mirrors `NetworkCaptureStatus` in `TetherCore`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkCaptureStatus {
    pub device_id: String,
    pub is_capturing: bool,
    pub route_reset_pending: bool,
    /// Which capture runs, while capturing: new each time capture starts.
    pub capture_id: Option<u64>,
    pub routing: FfiNetworkRouting,
    pub proxy_host: Option<String>,
    pub proxy_port: Option<u16>,
    pub proxy_credentials: Option<FfiNetworkProxyCredentials>,
    pub certificate_download_url: Option<String>,
    pub has_seen_traffic: bool,
    pub has_downloaded_certificate: bool,
    pub certificate_trust: FfiNetworkCertificateTrust,
    pub conditions: Option<FfiNetworkConditions>,
    /// A step a person must still do before HTTPS can be read, in one sentence.
    pub certificate_step: Option<String>,
}

/// Whether this start created the running capture, decided while holding the proxy's turn.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkCaptureStart {
    pub status: FfiNetworkCaptureStatus,
    pub started: bool,
}

/// Mirrors `NetworkError`; each message is written for the agent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiNetworkHostError {
    #[error("{message}")]
    Unsupported { message: String },
    #[error("{message}")]
    NotFound { message: String },
    #[error("{message}")]
    Failed { message: String },
    /// A file could not be written; `code` is the system's error number.
    #[error("{}", io::Error::from_raw_os_error(*code))]
    NotWritten { code: i32 },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiNetworkHostError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: format!("The network host failed unexpectedly: {}", error.reason),
        }
    }
}

/// Which of a device's requests a tool asks for. Swift only hands it on to the engine that
/// recorded them (`FfiNetworkEngine.selectRequests`), so what a filter means is decided in
/// `tether-core` alone.
#[derive(Debug, uniffi::Object)]
pub struct FfiNetworkQuery(RequestQuery);

impl FfiNetworkQuery {
    /// Picks from what the engine has recorded, oldest first, and copies what was picked.
    pub(crate) fn select(&self, requests: &[&Request]) -> RequestSelection<Request> {
        self.0.select(requests.iter().copied(), facts).cloned()
    }
}

fn facts(request: &Request) -> RequestFacts<'_> {
    RequestFacts {
        id: request.id,
        method: &request.method,
        url: &request.url,
        status: request.status,
        failed: matches!(request.state, RequestState::Failed(_)),
        started_at: request.started_at,
        responded_at: request.responded_at,
        finished_at: request.finished_at,
    }
}

/// The answer to an [`FfiNetworkQuery`]. Mirrors `RequestSelection` in `tether-core`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkSelection {
    /// How many requests the caller may see, and the ids they span.
    pub recorded: u64,
    pub oldest_id: Option<u64>,
    pub newest_id: Option<u64>,
    /// How many of them match the filter.
    pub matching: u64,
    /// The newest matches, as many as were asked for, oldest first.
    pub requests: Vec<FfiNetworkRequest>,
}

/// Network capture, implemented in Swift over `NetworkCaptureService`.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiNetworkHost: Send + Sync {
    async fn status(
        &self,
        device_id: String,
    ) -> Result<FfiNetworkCaptureStatus, FfiNetworkHostError>;
    async fn start_capture(
        &self,
        device_id: String,
    ) -> Result<FfiNetworkCaptureStart, FfiNetworkHostError>;
    async fn stop_capture(&self, device_id: String) -> Result<(), FfiNetworkHostError>;
    async fn requests(
        &self,
        device_id: String,
    ) -> Result<Vec<FfiNetworkRequest>, FfiNetworkHostError>;
    /// What `query` asks of the device's requests; None when the host cannot select where they
    /// are recorded, and `requests` has to bring them all.
    async fn select_requests(
        &self,
        device_id: String,
        query: Arc<FfiNetworkQuery>,
    ) -> Result<Option<FfiNetworkSelection>, FfiNetworkHostError>;
    async fn body(
        &self,
        request_id: u64,
        part: FfiNetworkBodyPart,
    ) -> Result<Option<FfiNetworkBody>, FfiNetworkHostError>;
    async fn clear(&self, device_id: String) -> Result<(), FfiNetworkHostError>;
    async fn export_har(
        &self,
        device_id: String,
        request_ids: Option<Vec<u64>>,
        file: String,
    ) -> Result<u64, FfiNetworkHostError>;
    async fn curl_command(&self, request_id: u64) -> Result<String, FfiNetworkHostError>;
    /// Applies network conditions (None lifts them) and returns the status afterwards.
    async fn set_conditions(
        &self,
        device_id: String,
        conditions: Option<FfiNetworkConditions>,
    ) -> Result<FfiNetworkCaptureStatus, FfiNetworkHostError>;
    /// The same, only while the capture `capture_id` runs, checked in the same step as the
    /// change: fails, changing nothing, once that capture has stopped or another started.
    async fn set_conditions_on_capture(
        &self,
        device_id: String,
        capture_id: u64,
        conditions: Option<FfiNetworkConditions>,
    ) -> Result<FfiNetworkCaptureStatus, FfiNetworkHostError>;
}

// MARK: Conversions

impl From<FfiNetworkHostError> for NetworkError {
    fn from(e: FfiNetworkHostError) -> Self {
        match e {
            FfiNetworkHostError::Unsupported { message } => Self::Unsupported(message),
            FfiNetworkHostError::NotFound { message } => Self::NotFound(message),
            FfiNetworkHostError::Failed { message } => Self::Failed(message),
            FfiNetworkHostError::NotWritten { .. } => Self::NotWritten(e.to_string()),
            FfiNetworkHostError::Cancelled => Self::Cancelled,
        }
    }
}

impl From<FfiNetworkHeader> for NetworkHeader {
    fn from(h: FfiNetworkHeader) -> Self {
        Self {
            name: h.name,
            value: h.value,
        }
    }
}

impl From<FfiNetworkRequestKind> for NetworkKind {
    fn from(k: FfiNetworkRequestKind) -> Self {
        match k {
            FfiNetworkRequestKind::Http => Self::Http,
            FfiNetworkRequestKind::WebSocket => Self::WebSocket,
            FfiNetworkRequestKind::Tunnel => Self::Tunnel,
        }
    }
}

impl From<FfiNetworkRequestState> for NetworkState {
    fn from(s: FfiNetworkRequestState) -> Self {
        match s {
            FfiNetworkRequestState::Pending => Self::Pending,
            FfiNetworkRequestState::Receiving => Self::Receiving,
            FfiNetworkRequestState::Completed => Self::Completed,
            FfiNetworkRequestState::Failed { reason } => Self::Failed(reason),
        }
    }
}

impl From<FfiNetworkRequest> for NetworkRequest {
    fn from(r: FfiNetworkRequest) -> Self {
        Self {
            id: r.id,
            device_id: r.device_id,
            kind: r.kind.into(),
            state: r.state.into(),
            method: r.method,
            url: r.url,
            host: r.host,
            http_version: r.http_version,
            request_headers: r.request_headers.into_iter().map(Into::into).collect(),
            request_body_size: r.request_body_size,
            status: r.status,
            response_headers: r.response_headers.into_iter().map(Into::into).collect(),
            response_body_size: r.response_body_size,
            started_at: r.started_at,
            responded_at: r.responded_at,
            finished_at: r.finished_at,
            conditions: r.conditions,
        }
    }
}

impl From<RequestSelection<Request>> for FfiNetworkSelection {
    fn from(s: RequestSelection<Request>) -> Self {
        Self {
            recorded: s.recorded as u64,
            oldest_id: s.oldest_id,
            newest_id: s.newest_id,
            matching: s.matching as u64,
            requests: s.requests.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<FfiNetworkSelection> for RequestSelection<NetworkRequest> {
    fn from(s: FfiNetworkSelection) -> Self {
        Self {
            recorded: s.recorded as usize,
            oldest_id: s.oldest_id,
            newest_id: s.newest_id,
            matching: s.matching as usize,
            requests: s.requests.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<FfiNetworkConditions> for NetworkConditions {
    fn from(c: FfiNetworkConditions) -> Self {
        Self {
            label: c.label,
            latency_ms: c.latency_ms,
            download_kbps: c.download_kbps,
            upload_kbps: c.upload_kbps,
            failure_percent: c.failure_percent,
            offline: c.offline,
            hosts: c.hosts,
        }
    }
}

impl From<NetworkConditions> for FfiNetworkConditions {
    fn from(c: NetworkConditions) -> Self {
        Self {
            label: c.label,
            latency_ms: c.latency_ms,
            download_kbps: c.download_kbps,
            upload_kbps: c.upload_kbps,
            failure_percent: c.failure_percent,
            offline: c.offline,
            hosts: c.hosts,
        }
    }
}

impl From<NetworkBodyPart> for FfiNetworkBodyPart {
    fn from(p: NetworkBodyPart) -> Self {
        match p {
            NetworkBodyPart::Request => Self::Request,
            NetworkBodyPart::Response => Self::Response,
        }
    }
}

impl From<FfiNetworkBody> for NetworkBody {
    fn from(b: FfiNetworkBody) -> Self {
        Self {
            data: b.data,
            is_truncated: b.is_truncated,
            content_type: b.content_type,
        }
    }
}

impl From<FfiNetworkCertificateTrust> for CertificateTrust {
    fn from(t: FfiNetworkCertificateTrust) -> Self {
        match t {
            FfiNetworkCertificateTrust::Unknown => Self::Unknown,
            FfiNetworkCertificateTrust::Trusted => Self::Trusted,
            FfiNetworkCertificateTrust::Rejected => Self::Rejected,
        }
    }
}

impl From<FfiNetworkRouting> for NetworkRouting {
    fn from(r: FfiNetworkRouting) -> Self {
        match r {
            FfiNetworkRouting::Automatic => Self::Automatic,
            FfiNetworkRouting::Manual => Self::Manual,
        }
    }
}

impl From<FfiNetworkCaptureStatus> for NetworkCaptureStatus {
    fn from(s: FfiNetworkCaptureStatus) -> Self {
        Self {
            device_id: s.device_id,
            is_capturing: s.is_capturing,
            route_reset_pending: s.route_reset_pending,
            capture_id: s.capture_id,
            routing: s.routing.into(),
            proxy_host: s.proxy_host,
            proxy_port: s.proxy_port,
            proxy_credentials: s.proxy_credentials.map(|c| NetworkProxyCredentials {
                user: c.user,
                password: c.password,
            }),
            certificate_download_url: s.certificate_download_url,
            has_seen_traffic: s.has_seen_traffic,
            has_downloaded_certificate: s.has_downloaded_certificate,
            certificate_trust: s.certificate_trust.into(),
            conditions: s.conditions.map(Into::into),
            certificate_step: s.certificate_step,
        }
    }
}

/// The Swift host as a `tether-core` `NetworkHost`.
pub struct NetworkHostAdapter(pub Arc<dyn FfiNetworkHost>);

#[async_trait]
impl NetworkHost for NetworkHostAdapter {
    async fn status(&self, device_id: &str) -> NetworkResult<NetworkCaptureStatus> {
        Ok(self.0.status(device_id.into()).await?.into())
    }

    async fn start_capture_reporting(
        &self,
        device_id: &str,
    ) -> NetworkResult<(NetworkCaptureStatus, bool)> {
        let result = self.0.start_capture(device_id.into()).await?;
        Ok((result.status.into(), result.started))
    }

    async fn stop_capture(&self, device_id: &str) -> NetworkResult<()> {
        Ok(self.0.stop_capture(device_id.into()).await?)
    }

    async fn requests(&self, device_id: &str) -> NetworkResult<Vec<NetworkRequest>> {
        let requests = self.0.requests(device_id.into()).await?;
        Ok(requests.into_iter().map(Into::into).collect())
    }

    async fn select_requests(
        &self,
        device_id: &str,
        query: &RequestQuery,
    ) -> NetworkResult<RequestSelection<NetworkRequest>> {
        let asked = Arc::new(FfiNetworkQuery(query.clone()));
        match self.0.select_requests(device_id.into(), asked).await? {
            Some(selection) => Ok(selection.into()),
            None => Ok(query.select_from_all(&self.requests(device_id).await?)),
        }
    }

    async fn body(
        &self,
        request_id: u64,
        part: NetworkBodyPart,
    ) -> NetworkResult<Option<NetworkBody>> {
        Ok(self.0.body(request_id, part.into()).await?.map(Into::into))
    }

    async fn clear(&self, device_id: &str) -> NetworkResult<()> {
        Ok(self.0.clear(device_id.into()).await?)
    }

    async fn export_har(
        &self,
        device_id: &str,
        request_ids: Option<Vec<u64>>,
        file: &Path,
    ) -> NetworkResult<usize> {
        let file = file.to_string_lossy().into_owned();
        let count = self
            .0
            .export_har(device_id.into(), request_ids, file)
            .await?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    async fn curl_command(&self, request_id: u64) -> NetworkResult<String> {
        Ok(self.0.curl_command(request_id).await?)
    }

    async fn set_conditions(
        &self,
        device_id: &str,
        conditions: Option<NetworkConditions>,
    ) -> NetworkResult<NetworkCaptureStatus> {
        Ok(self
            .0
            .set_conditions(device_id.into(), conditions.map(Into::into))
            .await?
            .into())
    }

    async fn set_conditions_on_capture(
        &self,
        device_id: &str,
        capture_id: u64,
        conditions: Option<NetworkConditions>,
    ) -> NetworkResult<NetworkCaptureStatus> {
        Ok(self
            .0
            .set_conditions_on_capture(device_id.into(), capture_id, conditions.map(Into::into))
            .await?
            .into())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    #[test]
    fn errors_keep_their_message() {
        let error: NetworkError = FfiNetworkHostError::NotFound {
            message: "No request 7.".into(),
        }
        .into();
        assert_eq!(error, NetworkError::NotFound("No request 7.".into()));
        assert_eq!(
            NetworkError::from(FfiNetworkHostError::Cancelled),
            NetworkError::Cancelled
        );
        assert_eq!(
            NetworkError::from(FfiNetworkHostError::NotWritten { code: 28 }),
            NetworkError::NotWritten("No space left on device (os error 28)".into())
        );
    }

    #[test]
    fn an_idle_proxy_can_still_need_its_guest_route_reset() {
        let status = NetworkCaptureStatus::from(FfiNetworkCaptureStatus {
            device_id: "D".into(),
            is_capturing: false,
            route_reset_pending: true,
            capture_id: None,
            routing: FfiNetworkRouting::Automatic,
            proxy_host: None,
            proxy_port: None,
            proxy_credentials: None,
            certificate_download_url: None,
            has_seen_traffic: false,
            has_downloaded_certificate: false,
            certificate_trust: FfiNetworkCertificateTrust::Unknown,
            conditions: None,
            certificate_step: None,
        });
        assert!(!status.is_capturing);
        assert!(status.route_reset_pending);
        assert!(!NetworkCaptureStatus::new("D").route_reset_pending);
    }

    #[test]
    fn requests_convert_field_for_field() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
        let ffi = FfiNetworkRequest {
            id: 3,
            device_id: "D".into(),
            kind: FfiNetworkRequestKind::WebSocket,
            state: FfiNetworkRequestState::Failed {
                reason: "Closed.".into(),
            },
            method: "GET".into(),
            url: "https://example.com/".into(),
            host: "example.com".into(),
            http_version: Some("HTTP/1.1".into()),
            request_headers: vec![FfiNetworkHeader {
                name: "accept".into(),
                value: "*/*".into(),
            }],
            request_body_size: 1,
            status: Some(101),
            response_headers: vec![],
            response_body_size: 2,
            started_at: at,
            responded_at: Some(at),
            finished_at: None,
            conditions: Some("3G, +100 ms".into()),
        };
        let request = NetworkRequest::from(ffi);
        assert_eq!(request.kind, NetworkKind::WebSocket);
        assert_eq!(request.state, NetworkState::Failed("Closed.".into()));
        assert_eq!(request.request_header("accept"), Some("*/*"));
        assert_eq!((request.status, request.finished_at), (Some(101), None));
        assert_eq!(request.conditions.as_deref(), Some("3G, +100 ms"));
    }
}

#[cfg(test)]
mod condition_tests {
    use super::*;

    #[test]
    fn conditions_convert_both_ways() {
        let core = NetworkConditions {
            label: "Edge".into(),
            latency_ms: 400,
            download_kbps: Some(240),
            upload_kbps: None,
            failure_percent: 3,
            offline: false,
            hosts: vec!["*.example.com".into()],
        };
        let ffi = FfiNetworkConditions::from(core.clone());
        assert_eq!(NetworkConditions::from(ffi.clone()), core);
        let engine = tether_net::Conditions::from(ffi.clone());
        assert_eq!(engine.latency, std::time::Duration::from_millis(400));
        assert_eq!(FfiNetworkConditions::from(engine), ffi);
    }
}

/// Tools ask an engine in place; the answers must be the ones the whole history would give.
#[cfg(test)]
mod selection_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    use tether_core::network::{RequestFilter, StatusFilter};
    use tether_net::{Header, RequestKind};

    use super::*;
    use crate::net::{FfiNetworkEngine, FfiNetworkEngineConfig};

    /// The engine as Swift hosts it, counting the requests that cross to the tools.
    struct EngineHost {
        engine: Arc<FfiNetworkEngine>,
        in_place: bool,
        crossed: AtomicUsize,
    }

    #[async_trait]
    impl FfiNetworkHost for EngineHost {
        async fn requests(
            &self,
            device_id: String,
        ) -> Result<Vec<FfiNetworkRequest>, FfiNetworkHostError> {
            let requests = self.engine.requests(device_id);
            self.crossed.fetch_add(requests.len(), Ordering::SeqCst);
            Ok(requests)
        }
        async fn select_requests(
            &self,
            device_id: String,
            query: Arc<FfiNetworkQuery>,
        ) -> Result<Option<FfiNetworkSelection>, FfiNetworkHostError> {
            if !self.in_place {
                return Ok(None);
            }
            let selection = self.engine.select_requests(device_id, query);
            self.crossed
                .fetch_add(selection.requests.len(), Ordering::SeqCst);
            Ok(Some(selection))
        }
        async fn status(&self, _: String) -> Result<FfiNetworkCaptureStatus, FfiNetworkHostError> {
            unreachable!()
        }
        async fn start_capture(
            &self,
            _: String,
        ) -> Result<FfiNetworkCaptureStart, FfiNetworkHostError> {
            unreachable!()
        }
        async fn stop_capture(&self, _: String) -> Result<(), FfiNetworkHostError> {
            unreachable!()
        }
        async fn body(
            &self,
            _: u64,
            _: FfiNetworkBodyPart,
        ) -> Result<Option<FfiNetworkBody>, FfiNetworkHostError> {
            unreachable!()
        }
        async fn clear(&self, _: String) -> Result<(), FfiNetworkHostError> {
            unreachable!()
        }
        async fn export_har(
            &self,
            _: String,
            _: Option<Vec<u64>>,
            _: String,
        ) -> Result<u64, FfiNetworkHostError> {
            unreachable!()
        }
        async fn curl_command(&self, _: u64) -> Result<String, FfiNetworkHostError> {
            unreachable!()
        }
        async fn set_conditions(
            &self,
            _: String,
            _: Option<FfiNetworkConditions>,
        ) -> Result<FfiNetworkCaptureStatus, FfiNetworkHostError> {
            unreachable!()
        }
        async fn set_conditions_on_capture(
            &self,
            _: String,
            _: u64,
            _: Option<FfiNetworkConditions>,
        ) -> Result<FfiNetworkCaptureStatus, FfiNetworkHostError> {
            unreachable!()
        }
    }

    fn at(millis: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_000 + millis)
    }

    /// The same numbers every run (xorshift).
    struct Numbers(u64);

    impl Numbers {
        fn below(&mut self, end: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % end
        }
        fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.below(from.len() as u64) as usize]
        }
    }

    /// The `n`th request of a capture that sends one every 10 ms.
    fn request(n: u64, random: &mut Numbers) -> Request {
        let kind = random.pick(&[
            RequestKind::Http,
            RequestKind::Http,
            RequestKind::Http,
            RequestKind::WebSocket,
            RequestKind::Tunnel,
        ]);
        let state = match random.below(8) {
            0 => RequestState::Pending,
            1 => RequestState::Receiving,
            2 => RequestState::Failed("The server closed the connection.".into()),
            _ => RequestState::Completed,
        };
        let pending = state == RequestState::Pending;
        let started = 10 * n;
        let header = |name: &str, value: String| Header {
            name: name.into(),
            value,
        };
        Request {
            id: 0,
            device_id: random.pick(&["a", "a", "b"]).into(),
            kind,
            method: random
                .pick(&["GET", "get", "POST", "PUT", "CONNECT"])
                .into(),
            url: format!(
                "https://{}.example.com/{}/{n}",
                random.pick(&["API", "cdn"]),
                random.pick(&["Items", "items", "\u{c9}t\u{e9}", ""])
            ),
            host: "api.example.com".into(),
            http_version: random.pick(&[Some("HTTP/2"), None]).map(Into::into),
            request_headers: vec![header("cookie", "c".repeat(random.below(400) as usize))],
            request_body_size: random.below(100),
            status: (!pending).then(|| random.pick(&[200, 204, 301, 399, 400, 404, 500, 599])),
            response_headers: vec![header("content-type", "application/json".into())],
            response_body_size: random.below(100_000),
            started_at: at(started),
            responded_at: (!pending).then(|| at(started + random.below(500))),
            finished_at: (state == RequestState::Completed)
                .then(|| at(started + 500 + random.below(500))),
            conditions: random.pick(&[Some("3G, +100 ms"), None]).map(Into::into),
            state,
        }
    }

    const SENT: u64 = 1_200;
    const KEPT: u64 = 600;

    /// An engine that recorded more than it keeps, for devices "a" and "b" in turns.
    fn engine() -> Arc<FfiNetworkEngine> {
        let engine = FfiNetworkEngine::new(FfiNetworkEngineConfig {
            data_dir: tether_scratch::folder("selection")
                .to_string_lossy()
                .into_owned(),
            max_requests_per_device: Some(KEPT),
            max_body_bytes: None,
            max_total_body_bytes_per_device: None,
        })
        .unwrap();
        let mut random = Numbers(0x7e7e_2026);
        for n in 0..SENT {
            engine.record(request(n, &mut random));
        }
        engine
    }

    fn hosts(engine: &Arc<FfiNetworkEngine>) -> [(Arc<EngineHost>, NetworkHostAdapter); 2] {
        [true, false].map(|in_place| {
            let host = Arc::new(EngineHost {
                engine: engine.clone(),
                in_place,
                crossed: AtomicUsize::new(0),
            });
            (host.clone(), NetworkHostAdapter(host))
        })
    }

    fn filters() -> Vec<RequestFilter> {
        let any = RequestFilter::default;
        let url = |text: &str| Some(text.to_owned());
        let mut filters = vec![
            any(),
            RequestFilter {
                url_contains: url("https://"),
                ..any()
            },
            RequestFilter {
                url_contains: url("items"),
                ..any()
            },
            RequestFilter {
                url_contains: url("\u{e9}t\u{e9}"),
                ..any()
            },
            RequestFilter {
                url_contains: url("nowhere"),
                ..any()
            },
            RequestFilter {
                method: Some("GET".into()),
                ..any()
            },
            RequestFilter {
                url_contains: url("api.example.com/items"),
                method: Some("POST".into()),
                status: Some(StatusFilter::Error),
                after_id: Some(400),
                before_id: Some(1_100),
                changed_after: Some(at(6_000)),
            },
        ];
        for status in [
            StatusFilter::Exact(404),
            StatusFilter::Exact(418),
            StatusFilter::Class(2),
            StatusFilter::Class(5),
            StatusFilter::Error,
        ] {
            filters.push(RequestFilter {
                status: Some(status),
                ..any()
            });
        }
        for id in [0, 1, 700, SENT - 1, SENT, u64::MAX] {
            filters.push(RequestFilter {
                after_id: Some(id),
                ..any()
            });
            filters.push(RequestFilter {
                before_id: Some(id),
                ..any()
            });
        }
        for millis in [0, 6_000, 11_990, 12_500, 20_000] {
            filters.push(RequestFilter {
                changed_after: Some(at(millis)),
                ..any()
            });
        }
        filters
    }

    #[tokio::test]
    async fn a_selection_in_place_equals_one_from_the_whole_history() {
        let engine = engine();
        let [(_, in_place), _] = hosts(&engine);
        let mut brought = 0;
        for device in ["a", "b", "never captured"] {
            let history = in_place.requests(device).await.unwrap();
            for since in [None, Some(at(0)), Some(at(8_000)), Some(at(90_000))] {
                let mut queries = vec![RequestQuery::count(since)];
                for id in [0, 1, 700, 1_000, 1_001, 1_002, SENT, SENT + 1, u64::MAX] {
                    queries.push(RequestQuery::one(id, since));
                }
                for filter in filters() {
                    queries.extend([0, 1, 200, usize::MAX].map(|limit| RequestQuery {
                        since,
                        filter: filter.clone(),
                        limit,
                    }));
                }
                for query in queries {
                    let selection = in_place.select_requests(device, &query).await.unwrap();
                    assert_eq!(
                        selection,
                        query.select_from_all(&history),
                        "{device} {query:?}"
                    );
                    assert!(selection.requests.iter().all(|r| r.device_id == device));
                    brought += selection.requests.len();
                }
            }
        }
        assert!(brought > 10_000, "the table selects something: {brought}");
        let all = in_place
            .select_requests("a", &RequestQuery::count(None))
            .await
            .unwrap();
        assert_eq!(all.recorded as u64, KEPT);
        engine.clear("a".into());
        let none = in_place
            .select_requests("a", &RequestQuery::count(None))
            .await;
        assert_eq!(none.unwrap(), RequestSelection::default());
    }

    #[tokio::test]
    async fn only_the_requests_asked_for_cross_to_the_tools() {
        let engine = engine();
        let [(host, in_place), (whole, from_all)] = hosts(&engine);
        let newest = engine.requests("a".into()).last().unwrap().id;
        for (query, expected) in [
            (RequestQuery::count(None), 0),
            (RequestQuery::one(newest, None), 1),
            (
                RequestQuery {
                    limit: 50,
                    ..RequestQuery::default()
                },
                50,
            ),
        ] {
            host.crossed.store(0, Ordering::SeqCst);
            in_place.select_requests("a", &query).await.unwrap();
            assert_eq!(host.crossed.load(Ordering::SeqCst), expected, "{query:?}");
        }
        // A host that cannot select still answers, at the price of the whole history.
        let count = from_all
            .select_requests("a", &RequestQuery::count(None))
            .await;
        assert_eq!(count.unwrap().recorded as u64, KEPT);
        assert_eq!(whole.crossed.load(Ordering::SeqCst) as u64, KEPT);
    }

    /// Requests that arrive during a read are in it or not, never half.
    #[test]
    fn a_selection_is_whole_while_requests_arrive() {
        let engine = engine();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut random = Numbers(7);
                for n in SENT..2 * SENT {
                    engine.record(request(n, &mut random));
                }
            });
            let mut newest = 0;
            while !writer.is_finished() {
                let query = Arc::new(FfiNetworkQuery(RequestQuery {
                    limit: 20,
                    ..RequestQuery::default()
                }));
                let selection = engine.select_requests("a".into(), query);
                assert_eq!((selection.recorded, selection.matching), (KEPT, KEPT));
                assert_eq!(selection.requests.len(), 20);
                assert_eq!(selection.requests.last().map(|r| r.id), selection.newest_id);
                assert!(selection.requests.is_sorted_by_key(|r| r.id));
                assert!(selection.newest_id >= Some(newest));
                newest = selection.newest_id.unwrap();
            }
        });
    }
}
