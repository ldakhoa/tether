//! Remote control in a web browser: the foreign trait the app implements for
//! `start_browser_pairing`, its records, and the adapter that makes it a `tether-core`
//! `BrowserHost`.
//!
//! Rust owns the tool, its question and its result; the app owns the remote control server, the
//! pairing code and the certificate, and turns them on for the run only.

use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use tether_core::browser_host::{
    BrowserHost, BrowserManagement, BrowserPairing, BrowserPairingRequest,
};

#[uniffi::remote(Enum)]
pub enum BrowserManagement {
    Clients,
    Disconnect { id: String },
    DisconnectAll,
    Rotate,
}

/// What the agent asked for, besides browser access on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBrowserPairingRequest {
    /// Also serve the page over HTTPS on the local network, for this run.
    pub network: bool,
    /// Also let machines on this Mac's Tailscale tailnet connect, for this run.
    pub tailscale: bool,
    /// Extra host names for a proxy on this Mac, for this run.
    pub allow_hosts: Vec<String>,
}

/// An open pairing code and the page's addresses; see `tether_core::browser_host::BrowserPairing`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBrowserPairing {
    pub code: String,
    pub expires_at: Option<SystemTime>,
    pub attempts_left: u32,
    pub local_link: String,
    pub port: u16,
    pub network_links: Vec<String>,
    pub tailnet_links: Vec<String>,
    pub certificate_fingerprint: Option<String>,
    pub network_problem: Option<String>,
    pub tailnet_problem: Option<String>,
    pub allowed_hosts: Vec<String>,
    pub turned_on_remote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiBrowserError {
    /// Browser access could not start or pairing could not open; the message says why.
    #[error("{message}")]
    Refused { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiBrowserError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Refused {
            message: format!("Browser pairing failed unexpectedly: {}", error.reason),
        }
    }
}

/// Remote control in a web browser, implemented in Swift by `BrowserAdapter` over the app's
/// `AgentBrowserControl`.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiBrowserHost: Send + Sync {
    fn manages_clients(&self) -> bool;
    async fn manage_clients(&self, action: BrowserManagement) -> Result<String, FfiBrowserError>;

    /// Turns remote control and browser access on for this run when they are off, applies the
    /// request, opens a pairing code and returns it with the page's addresses.
    async fn start_browser_pairing(
        &self,
        request: FfiBrowserPairingRequest,
    ) -> Result<FfiBrowserPairing, FfiBrowserError>;
}

pub struct BrowserHostAdapter(pub Arc<dyn FfiBrowserHost>);

#[async_trait]
impl BrowserHost for BrowserHostAdapter {
    fn manages_clients(&self) -> bool {
        self.0.manages_clients()
    }

    async fn manage_clients(&self, action: BrowserManagement) -> Result<String, String> {
        self.0
            .manage_clients(action)
            .await
            .map_err(|FfiBrowserError::Refused { message }| message)
    }

    async fn start_browser_pairing(
        &self,
        request: BrowserPairingRequest,
    ) -> Result<BrowserPairing, String> {
        let pairing = self
            .0
            .start_browser_pairing(FfiBrowserPairingRequest {
                network: request.network,
                tailscale: request.tailscale,
                allow_hosts: request.allow_hosts,
            })
            .await
            .map_err(|FfiBrowserError::Refused { message }| message)?;
        Ok(BrowserPairing {
            code: pairing.code,
            expires_at: pairing.expires_at,
            attempts_left: pairing.attempts_left,
            local_link: pairing.local_link,
            port: pairing.port,
            network_links: pairing.network_links,
            tailnet_links: pairing.tailnet_links,
            certificate_fingerprint: pairing.certificate_fingerprint,
            network_problem: pairing.network_problem,
            tailnet_problem: pairing.tailnet_problem,
            allowed_hosts: pairing.allowed_hosts,
            turned_on_remote: pairing.turned_on_remote,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        requests: Mutex<Vec<FfiBrowserPairingRequest>>,
        refuses: bool,
    }

    #[async_trait]
    impl FfiBrowserHost for Recorder {
        fn manages_clients(&self) -> bool {
            false
        }
        async fn manage_clients(&self, _: BrowserManagement) -> Result<String, FfiBrowserError> {
            unreachable!()
        }

        async fn start_browser_pairing(
            &self,
            request: FfiBrowserPairingRequest,
        ) -> Result<FfiBrowserPairing, FfiBrowserError> {
            if self.refuses {
                return Err(FfiBrowserError::Refused {
                    message: "The port is in use.".into(),
                });
            }
            self.requests.lock().unwrap().push(request);
            Ok(FfiBrowserPairing {
                code: "123456".into(),
                expires_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(60)),
                attempts_left: 5,
                local_link: "http://localhost:48632/#pair=123456".into(),
                port: 48632,
                network_links: vec!["https://192.0.2.4:48634/#pair=123456".into()],
                tailnet_links: vec!["https://100.64.0.5:48634/#pair=123456".into()],
                certificate_fingerprint: Some("AB CD".into()),
                network_problem: None,
                tailnet_problem: None,
                allowed_hosts: vec!["mac.example.ts.net".into()],
                turned_on_remote: false,
            })
        }
    }

    #[tokio::test]
    async fn requests_reach_the_host_and_the_pairing_comes_back() {
        let recorder = Arc::new(Recorder::default());
        let adapter = BrowserHostAdapter(recorder.clone());
        let pairing = adapter
            .start_browser_pairing(BrowserPairingRequest {
                network: true,
                tailscale: true,
                allow_hosts: vec!["mac.example.ts.net".into()],
            })
            .await
            .unwrap();
        assert_eq!(pairing.code, "123456");
        assert_eq!(pairing.port, 48632);
        assert_eq!(
            pairing.network_links,
            ["https://192.0.2.4:48634/#pair=123456"]
        );
        assert_eq!(
            pairing.tailnet_links,
            ["https://100.64.0.5:48634/#pair=123456"]
        );
        assert_eq!(pairing.certificate_fingerprint.as_deref(), Some("AB CD"));
        assert!(!pairing.turned_on_remote);
        assert_eq!(
            *recorder.requests.lock().unwrap(),
            [FfiBrowserPairingRequest {
                network: true,
                tailscale: true,
                allow_hosts: vec!["mac.example.ts.net".into()],
            }]
        );
    }

    #[tokio::test]
    async fn a_refusal_comes_back_as_its_sentence() {
        let adapter = BrowserHostAdapter(Arc::new(Recorder {
            refuses: true,
            ..Recorder::default()
        }));
        assert_eq!(
            adapter
                .start_browser_pairing(BrowserPairingRequest::default())
                .await,
            Err("The port is in use.".to_owned())
        );
    }
}
