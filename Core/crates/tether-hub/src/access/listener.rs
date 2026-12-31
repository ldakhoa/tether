//! An optional TLS socket for operators without an existing reverse proxy.
//! New handshakes pick up a checked key pair. Established browser and Mac
//! sockets stay on their own connections during rotation.
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustls::ServerConfig;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio_rustls::TlsAcceptor;

use super::{MISSING, Origin, Settings, Version, load, public, state};
use crate::fleet::{Shared, now};
use crate::{HubConfig, accept_loop, log};

const BIND: &str =
    "Give --https a loopback or private IP on this computer. The port comes from --public-origin.";
const WRONG_ORIGIN: &str = "The certificate selection belongs to another public origin.";

/// The address of `--https`: loopback or a private one.
pub(crate) fn bind_address(input: &str) -> Result<IpAddr, &'static str> {
    let address = input.parse::<IpAddr>().map_err(|_| BIND)?;
    let private = match address {
        IpAddr::V4(ip) => {
            ip.is_private() || ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1])
        }
        IpAddr::V6(ip) => ip.is_unique_local(),
    };
    if address.is_loopback() || private {
        Ok(address)
    } else {
        Err(BIND)
    }
}

pub(crate) struct Listener {
    socket: TcpListener,
    dir: PathBuf,
    origin: Origin,
    active: Live,
    status: watch::Sender<Value>,
}

#[derive(Clone)]
pub(crate) struct Live {
    version: Version,
    acceptor: TlsAcceptor,
}

impl Live {
    fn checked(version: Version, origin: &Origin) -> Result<Self, &'static str> {
        // Use the exact bytes that passed validation. A file may be replaced
        // while the server is running, even between consecutive opens.
        let pair = version.recheck(origin)?;
        let config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| "Cannot configure TLS.")?
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(pair)));
        Ok(Self {
            version,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        })
    }

    pub(crate) fn current(&self) -> Option<TlsAcceptor> {
        (self.version.expires > now()).then(|| self.acceptor.clone())
    }

    fn summary(&self, address: SocketAddr, error: Option<&'static str>) -> Value {
        json!({"listen":address.to_string(),"sha256":self.version.fingerprint,
            "expires":self.version.expires, "reload_error":error})
    }
}

fn read_version(dir: &Path, origin: &Origin) -> Result<Version, &'static str> {
    let record = load(dir)?.ok_or(MISSING)?;
    if record.origin != origin.serialized() {
        return Err(WRONG_ORIGIN);
    }
    Ok(record.current)
}

pub(crate) async fn prepare(
    settings: &Settings,
    config: &HubConfig,
) -> Result<Option<Listener>, String> {
    let Some(ready) = ready(settings, config)? else {
        return Ok(None);
    };
    let Ready {
        dir,
        origin,
        address,
        active,
    } = ready;
    let socket = TcpListener::bind(address).await.map_err(
        |_| "Cannot bind HTTPS. Check the selected IP, public port and system permissions.",
    )?;
    let status = watch::channel(active.summary(address, None)).0;
    Ok(Some(Listener {
        socket,
        dir,
        origin,
        active,
        status,
    }))
}

/// What `--https` serves, before its address is taken.
pub(crate) struct Ready {
    dir: PathBuf,
    origin: Origin,
    address: SocketAddr,
    active: Live,
}

/// Where `--https` would serve, from the settings alone; None without it.
pub(crate) fn place(
    settings: &Settings,
    config: &HubConfig,
) -> Result<Option<(Origin, SocketAddr)>, String> {
    let Some(input) = settings.get("https") else {
        return Ok(None);
    };
    if !config.listen.ip().is_loopback() {
        return Err("Keep the HTTP --listen address on loopback when using --https.".into());
    }
    let origin = public(settings)?;
    let address = SocketAddr::new(bind_address(input)?, origin.port);
    if address == config.listen {
        return Err("Give --listen and --https different addresses or ports. The HTTPS port comes from --public-origin.".into());
    }
    Ok(Some((origin, address)))
}

/// The settings and the imported certificate of `--https`, checked without listening; None
/// without it. `config check` stops here.
pub(crate) fn ready(settings: &Settings, config: &HubConfig) -> Result<Option<Ready>, String> {
    let Some((origin, address)) = place(settings, config)? else {
        return Ok(None);
    };
    let dir = state(settings)?;
    let active = Live::checked(read_version(&dir, &origin)?, &origin)?;
    Ok(Some(Ready {
        dir,
        origin,
        address,
        active,
    }))
}

impl Listener {
    pub(crate) fn status(&self) -> watch::Receiver<Value> {
        self.status.subscribe()
    }

    pub(crate) async fn serve(self, shared: Arc<Shared>, budget: Arc<Semaphore>) {
        let Listener {
            socket,
            dir,
            origin,
            mut active,
            status,
        } = self;
        let address = socket.local_addr().expect("bound TCP listener");
        log(&format!("serving HTTPS on {address}"));
        let (sender, receiver) = watch::channel(active.clone());
        let reloader = async move {
            let mut problem = None;
            let mut last_check = tokio::time::Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let dir = dir.clone();
                let origin = origin.clone();
                let current = active.version.clone();
                // Reload after an atomic selection change. Also detect changed
                // or missing files periodically without trusting new bytes.
                let recheck = problem.is_some() || last_check.elapsed() >= Duration::from_secs(60);
                let result = tokio::task::spawn_blocking(move || {
                    let next = read_version(&dir, &origin)?;
                    if next == current {
                        if recheck {
                            next.recheck(&origin)?;
                        }
                        return Ok(None);
                    }
                    Live::checked(next, &origin).map(Some)
                })
                .await
                .unwrap_or(Err("Cannot check the HTTPS certificate."));
                let error = match result {
                    Ok(replacement) => {
                        if let Some(replacement) = replacement {
                            active = replacement;
                            sender.send_replace(active.clone());
                            crate::log_open(
                                crate::LogLevel::Info,
                                "loaded the new HTTPS certificate",
                            );
                        } else if !recheck {
                            continue;
                        }
                        last_check = tokio::time::Instant::now();
                        None
                    }
                    Err(message) => Some(message),
                };
                if error != problem {
                    match error {
                        Some(message) => crate::log_error(&format!(
                            "HTTPS certificate recheck failed. Keeping the last valid certificate until it expires. {message}"
                        )),
                        None => crate::log_open(
                            crate::LogLevel::Info,
                            "HTTPS certificate recheck succeeded",
                        ),
                    }
                }
                problem = error;
                status.send_replace(active.summary(address, error));
            }
        };
        tokio::select! {
            _=accept_loop(shared,socket,budget,Some(receiver))=>{},
            _=reloader=>{},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_keeps_http_and_https_on_distinct_sockets() {
        let settings = Settings::for_folder("state")
            .with_option("public-origin", "https://fleet.example.test:48640")
            .with_option("listen", "127.0.0.1:48640");
        let check = |settings: Settings| {
            let config = settings.hub_config(None).unwrap();
            place(&settings, &config)
        };
        assert!(check(settings.clone()).unwrap().is_none());
        assert!(
            check(settings.clone().with_option("https", "10.0.0.12"))
                .unwrap()
                .is_some()
        );
        let same_ip = settings.with_option("https", "127.0.0.1");
        assert!(
            check(same_ip.clone().with_option("listen", "127.0.0.1:48641"))
                .unwrap()
                .is_some()
        );
        assert!(
            matches!(check(same_ip), Err(error) if error.contains("--listen") && error.contains("--https"))
        );
    }

    #[test]
    fn explicitly_selected_interfaces_only() {
        for ok in [
            "127.0.0.1",
            "::1",
            "192.168.1.2",
            "172.16.1.2",
            "10.0.0.1",
            "fd12::3",
            "100.64.0.1",
        ] {
            assert!(bind_address(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "localhost",
            "0.0.0.0",
            "::",
            "::ffff:127.0.0.1",
            "203.0.113.2",
            "100.128.0.1",
            "127.0.0.1:8443",
        ] {
            assert!(bind_address(bad).is_err(), "{bad}");
        }
    }
}
