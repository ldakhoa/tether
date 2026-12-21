//! The `network_*` tools' host: the foreign trait Swift's `NetworkAdapter` implements over
//! `NetworkCaptureService`, and the adapter that makes it a `tether-core` `NetworkHost`.
//!
//! The records for requests, headers and bodies are the ones in [`crate::net`], which the
//! proxy engine object also uses; this module only adds the status and the conversions to the
//! `tether-core` types.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::network::{
    CertificateTrust, NetworkBody, NetworkBodyPart, NetworkCaptureStatus, NetworkConditions,
    NetworkError, NetworkHeader, NetworkHost, NetworkKind, NetworkRequest, NetworkResult,
    NetworkRouting, NetworkState,
};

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
    ) -> Result<Vec<u8>, FfiNetworkHostError>;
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
    ) -> NetworkResult<Vec<u8>> {
        Ok(self.0.export_har(device_id.into(), request_ids).await?)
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
