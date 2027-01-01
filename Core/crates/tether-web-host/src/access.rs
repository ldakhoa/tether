//! Who may use the page: the private link, the browsers that paired with it, and the host names
//! the page answers under. All of it lasts as long as the server.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use tether_core::browser_host::{
    BrowserHost, BrowserManagement, BrowserPairing, BrowserPairingRequest,
};
use tether_remote::connection::{HostConfig, TrustedClient};
use tether_remote::{
    HostConnection, KeyPair, PairingGate, PairingStatus, ProtocolError, VersionRange, fingerprint,
    generate_keypair,
};
use tokio_util::sync::CancellationToken;

use crate::lock;

const SPENT: &str = "Too many failed attempts. Run tether remote rotate for a new link.";

pub struct Access {
    port: u16,
    pub(crate) host_id: String,
    identity: KeyPair,
    gate: Arc<PairingGate>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// What the private link carries.
    token: Option<String>,
    hosts: Vec<Authority>,
    paired: Vec<TrustedClient>,
    /// The browsers connected now, by connection. Cancelling the token closes the connection.
    connected: HashMap<u64, (String, CancellationToken)>,
    next: u64,
}

impl Access {
    pub(crate) fn new(port: u16, hosts: &[String]) -> Result<Self, String> {
        let access = Self {
            port,
            host_id: uuid::Uuid::new_v4().to_string(),
            identity: generate_keypair(),
            gate: PairingGate::new().into(),
            state: Mutex::default(),
        };
        access.allow(hosts)?;
        Ok(access)
    }

    /// Opens the private link, or returns the one that is open.
    pub fn link(&self) -> Result<String, String> {
        Ok(self.pairing()?.local_link)
    }

    fn pairing(&self) -> Result<BrowserPairing, String> {
        let mut state = lock(&self.state);
        if state.token.is_none() {
            state.token = Some(self.gate.open_session());
        }
        let attempts_left = match self.gate.status() {
            PairingStatus::Open { attempts_left, .. }
            | PairingStatus::CoolingDown { attempts_left, .. } => attempts_left,
            PairingStatus::Closed | PairingStatus::Spent => 0,
        };
        let code = state
            .token
            .clone()
            .filter(|_| attempts_left > 0)
            .ok_or(SPENT)?;
        Ok(BrowserPairing {
            local_link: self.link_with(&code),
            code,
            expires_at: None,
            attempts_left,
            port: self.port,
            network_links: Vec::new(),
            tailnet_links: Vec::new(),
            certificate_fingerprint: None,
            network_problem: None,
            tailnet_problem: None,
            allowed_hosts: state.hosts.iter().map(Authority::to_string).collect(),
            turned_on_remote: true,
        })
    }

    fn link_with(&self, code: &str) -> String {
        format!("{}#pair={code}", self.address())
    }

    /// The page's address on this computer.
    pub fn address(&self) -> String {
        format!("http://localhost:{}/", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    fn allow(&self, names: &[String]) -> Result<(), String> {
        let mut wanted = Vec::new();
        for name in names {
            let host = Authority::parse(name).ok_or_else(|| {
                format!("{name} is not a host name. Use the proxy host without a scheme or path.")
            })?;
            wanted.push(host);
        }
        let hosts = &mut lock(&self.state).hosts;
        wanted.retain(|host| !hosts.contains(host));
        hosts.extend(wanted);
        Ok(())
    }

    /// The `Host` of a request when it is a name of this page. A page from elsewhere whose own
    /// name resolves to this computer sends that name, and gets nothing.
    pub(crate) fn host(&self, header: &str) -> Option<Authority> {
        let host = Authority::parse(header)?;
        self.allows(&host, &[80, 443]).then_some(host)
    }

    /// Whether a page from `origin` may open the WebSocket it asked for at `host`: only this page
    /// itself. A page behind a proxy has to come over HTTPS, whatever the proxy makes of `Host`.
    pub(crate) fn same_page(&self, origin: &str, host: &Authority) -> bool {
        let (secure, rest) = match (
            origin.strip_prefix("https://"),
            origin.strip_prefix("http://"),
        ) {
            (Some(rest), _) => (true, rest),
            (_, Some(rest)) => (false, rest),
            _ => return false,
        };
        let Some(from) = Authority::parse(rest) else {
            return false;
        };
        let port = from.port.unwrap_or(if secure { 443 } else { 80 });
        if !self.allows(&from, &[port]) || (!secure && !from.is_loopback()) {
            return false;
        }
        let same = from.host == host.host && host.port.is_none_or(|own| own == port);
        same || (!from.is_loopback() && host.is_loopback())
    }

    /// A loopback name may come with any port, since an SSH forward may use another than this
    /// server's.
    fn allows(&self, host: &Authority, when_missing: &[u16]) -> bool {
        host.is_loopback()
            || lock(&self.state).hosts.iter().any(|allowed| {
                allowed.host == host.host
                    && allowed.port.is_none_or(|port| match host.port {
                        Some(own) => own == port,
                        None => when_missing.contains(&port),
                    })
            })
    }

    /// Where the page may connect to, for its Content-Security-Policy.
    pub(crate) fn sockets(&self, host: Option<&Authority>) -> String {
        let mut allowed = vec!["'self'".to_owned()];
        if let Some(host) = host.filter(|host| !host.host.starts_with('[')) {
            allowed.extend([format!("ws://{host}"), format!("wss://{host}")]);
        }
        for host in &lock(&self.state).hosts {
            let port = host.port.map_or("*".into(), |port| port.to_string());
            allowed.push(format!("wss://{}:{port}", host.host));
        }
        allowed.join(" ")
    }

    pub(crate) fn connection(&self, host_name: &str) -> Result<HostConnection, ProtocolError> {
        HostConnection::new(
            HostConfig {
                host_id: self.host_id.clone(),
                host_name: host_name.to_owned(),
                identity: self.identity.clone(),
                versions: VersionRange::CURRENT,
            },
            lock(&self.state).paired.clone(),
            self.gate.clone(),
        )
    }

    /// Remembers a browser that paired with the code opened as `generation`. False when the link
    /// was changed meanwhile.
    pub(crate) fn paired(&self, client: TrustedClient, generation: Option<u64>) -> bool {
        let mut state = lock(&self.state);
        if generation != Some(self.gate.generation()) {
            return false;
        }
        state
            .paired
            .retain(|other| other.client_id != client.client_id);
        state.paired.push(client);
        true
    }

    /// Counts a browser as connected until the returned value is dropped; `None` when it is no
    /// longer paired.
    pub(crate) fn connected(
        self: &Arc<Self>,
        client_id: &str,
        end: CancellationToken,
    ) -> Option<Connected> {
        let mut state = lock(&self.state);
        state
            .paired
            .iter()
            .find(|paired| paired.client_id == client_id)?;
        state.next += 1;
        let number = state.next;
        state.connected.insert(number, (client_id.to_owned(), end));
        Some(Connected {
            access: self.clone(),
            number,
        })
    }

    pub(crate) fn is_browser(&self, client_id: &str) -> bool {
        lock(&self.state)
            .paired
            .iter()
            .any(|paired| paired.client_id == client_id)
    }

    fn disconnect(&self, id: Option<&str>) -> Vec<String> {
        let mut state = lock(&self.state);
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.paired)
            .into_iter()
            .partition(|paired| id.is_none_or(|id| id == paired.client_id));
        state.paired = kept;
        let mut gone: Vec<String> = gone.into_iter().map(|client| client.client_id).collect();
        for (client, end) in state.connected.values() {
            if gone.contains(client) {
                end.cancel();
            }
        }
        gone.sort();
        gone
    }
}

pub(crate) struct Connected {
    access: Arc<Access>,
    number: u64,
}

impl Drop for Connected {
    fn drop(&mut self) {
        lock(&self.access.state).connected.remove(&self.number);
    }
}

/// A host name and perhaps a port, as `Host` and `Origin` have them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Authority {
    host: String,
    port: Option<u16>,
}

impl Authority {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        let (host, port) = match text.rsplit_once(':') {
            Some((host, port)) if !port.ends_with(']') => (host, Some(port.parse().ok()?)),
            _ => (text.as_str(), None),
        };
        let valid = host == "[::1]"
            || host.len() <= 253
                && host.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                });
        valid.then(|| Self {
            host: host.to_owned(),
            port,
        })
    }

    fn is_loopback(&self) -> bool {
        ["localhost", "127.0.0.1", "[::1]"].contains(&self.host.as_str())
    }
}

impl std::fmt::Display for Authority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.host)?;
        self.port.map_or(Ok(()), |port| write!(f, ":{port}"))
    }
}

#[async_trait]
impl BrowserHost for Access {
    fn manages_clients(&self) -> bool {
        true
    }

    async fn manage_clients(&self, action: BrowserManagement) -> Result<String, String> {
        let answer = match action {
            BrowserManagement::Clients => {
                let state = lock(&self.state);
                let clients: Vec<_> = state
                    .paired
                    .iter()
                    .filter(|paired| {
                        let mut connected = state.connected.values();
                        connected.any(|(client, _)| *client == paired.client_id)
                    })
                    .map(|paired| {
                        json!({
                            "id": paired.client_id,
                            "name": paired.client_name,
                            "fingerprint": fingerprint(&paired.public_key),
                        })
                    })
                    .collect();
                json!({"clients": clients})
            }
            BrowserManagement::Disconnect { id } => {
                let gone = self.disconnect(Some(&id));
                if gone.is_empty() {
                    return Err(
                        "Unknown browser ID. Run tether remote clients to see connected browsers."
                            .into(),
                    );
                }
                json!({"disconnected": gone})
            }
            BrowserManagement::DisconnectAll => json!({"disconnected": self.disconnect(None)}),
            BrowserManagement::Rotate => {
                let token = self.gate.open_session();
                let link = self.link_with(&token);
                lock(&self.state).token = Some(token);
                json!({"url": link})
            }
        };
        Ok(answer.to_string())
    }

    async fn start_browser_pairing(
        &self,
        request: BrowserPairingRequest,
    ) -> Result<BrowserPairing, String> {
        if request.network || request.tailscale {
            return Err("On Linux the page is served to this computer only. Forward its port with SSH, or put a proxy with HTTPS in front of it and allow its host name.".into());
        }
        self.allow(&request.allow_hosts)?;
        self.pairing()
    }
}
