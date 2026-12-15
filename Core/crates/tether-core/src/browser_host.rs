//! Remote control in a web browser, for `start_browser_pairing`.
//!
//! The app serves a page on this Mac that mirrors and controls its devices once a browser has
//! paired with a short-lived code. [`BrowserHost`] is how the tool asks the app to make sure that
//! page is running and to open pairing; the app owns the server, the code and the certificate.
//! Whatever the call turns on lasts until Tether quits and is never saved in the person's
//! settings, so an agent cannot leave remote access on behind their back.

use std::time::SystemTime;

use async_trait::async_trait;

/// What the agent asked for, besides browser access on this Mac.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserPairingRequest {
    /// Also serve the page over HTTPS to other machines on the local network, for this run.
    pub network: bool,
    /// Also let machines on this Mac's Tailscale tailnet connect, for this run: browsers to the
    /// page over HTTPS and the iPhone app.
    pub tailscale: bool,
    /// Extra host names the page answers under for this run, for a proxy on this Mac that
    /// forwards to it (a reverse proxy or a tailnet name). Added to the person's own list.
    pub allow_hosts: Vec<String>,
}

/// An open pairing code and the addresses a browser opens to use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPairing {
    /// The code or session token a browser enters, or reads from a link's `#pair=` fragment.
    pub code: String,
    /// The deadline for a single-use code, or None for a reusable server session.
    pub expires_at: Option<SystemTime>,
    /// How many wrong tries the code takes before it closes.
    pub attempts_left: u32,
    /// `http://localhost:<port>/#pair=<code>`: the page on this Mac, with the code in the
    /// fragment, which never leaves the browser.
    pub local_link: String,
    /// The page's port on this Mac, for an SSH forward.
    pub port: u16,
    /// The same link on each of this Mac's local network addresses, over HTTPS, while network
    /// access runs. Empty otherwise.
    pub network_links: Vec<String>,
    /// The same link under this Mac's MagicDNS name and each tailnet IPv4 address, over HTTPS,
    /// while Tailscale is allowed and the Mac is on a tailnet. Empty otherwise.
    pub tailnet_links: Vec<String>,
    /// The SHA-256 fingerprint of the certificate the network and tailnet links are served with,
    /// to compare with the browser's warning page.
    pub certificate_fingerprint: Option<String>,
    /// Why network access is not running when it was asked for: it failed, or it is still
    /// starting. The links on this Mac work regardless.
    pub network_problem: Option<String>,
    /// Why the page cannot be reached over Tailscale when that was asked for, such as a Mac on no
    /// tailnet.
    pub tailnet_problem: Option<String>,
    /// Every host name a proxy may use for the page: the person's own list and this run's.
    pub allowed_hosts: Vec<String>,
    /// Whether remote control is on because of this run (this call, an earlier one or
    /// `tether headless --remote-browser`) rather than the person's setting. It stays on until
    /// Tether quits.
    pub turned_on_remote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserManagement {
    Clients,
    Disconnect { id: String },
    DisconnectAll,
    Rotate,
}

/// The app's browser access to remote control.
#[async_trait]
pub trait BrowserHost: Send + Sync {
    fn manages_clients(&self) -> bool {
        false
    }

    async fn manage_clients(&self, _action: BrowserManagement) -> Result<String, String> {
        Err("Browser management requires tether serve.".into())
    }

    /// Turns remote control and browser access on for this run when they are off (the person's
    /// saved settings stay as they are), applies `request`, opens a pairing code (replacing one
    /// that is open) and returns it with the page's addresses. Fails with a sentence for the
    /// agent when the page cannot be served, most often because another program has its port.
    async fn start_browser_pairing(
        &self,
        request: BrowserPairingRequest,
    ) -> Result<BrowserPairing, String>;
}

#[cfg(any(test, feature = "testing"))]
pub mod fake {
    //! A [`BrowserHost`] that answers with made-up addresses and records what it was asked.

    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;

    /// The page's port in the fake's answers.
    pub const PORT: u16 = 48632;

    #[derive(Default)]
    pub struct FakeBrowserHost {
        requests: Mutex<Vec<BrowserPairingRequest>>,
        refusal: Mutex<Option<String>>,
        manages_clients: bool,
    }

    impl FakeBrowserHost {
        /// Offer the standalone server's browser tools when checking its tool catalog.
        pub fn with_client_management(mut self) -> Self {
            self.manages_clients = true;
            self
        }

        /// The requests it was given, in order.
        pub fn requests(&self) -> Vec<BrowserPairingRequest> {
            self.requests.lock().unwrap().clone()
        }

        /// Every later call fails with `message`.
        pub fn refuse(&self, message: &str) {
            *self.refusal.lock().unwrap() = Some(message.to_owned());
        }
    }

    /// The answer the fake gives for `request`, at a fixed time.
    pub fn pairing(request: &BrowserPairingRequest) -> BrowserPairing {
        let network = request.network;
        let tailscale = request.tailscale;
        BrowserPairing {
            code: "428913".into(),
            expires_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_000_300)),
            attempts_left: 5,
            local_link: format!("http://localhost:{PORT}/#pair=428913"),
            port: PORT,
            network_links: if network {
                vec![
                    "https://test-mac.local:48634/#pair=428913".into(),
                    "https://192.0.2.4:48634/#pair=428913".into(),
                ]
            } else {
                Vec::new()
            },
            tailnet_links: if tailscale {
                vec![
                    "https://test-mac.example-tailnet.ts.net:48634/#pair=428913".into(),
                    "https://100.64.0.5:48634/#pair=428913".into(),
                ]
            } else {
                Vec::new()
            },
            certificate_fingerprint: (network || tailscale).then(|| "AB CD EF 01".into()),
            network_problem: None,
            tailnet_problem: None,
            allowed_hosts: request.allow_hosts.clone(),
            turned_on_remote: true,
        }
    }

    #[async_trait]
    impl BrowserHost for FakeBrowserHost {
        fn manages_clients(&self) -> bool {
            self.manages_clients
        }

        async fn start_browser_pairing(
            &self,
            request: BrowserPairingRequest,
        ) -> Result<BrowserPairing, String> {
            if let Some(message) = self.refusal.lock().unwrap().clone() {
                return Err(message);
            }
            let answer = pairing(&request);
            self.requests.lock().unwrap().push(request);
            Ok(answer)
        }
    }
}
