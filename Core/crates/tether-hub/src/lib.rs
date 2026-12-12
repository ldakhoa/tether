//! The fleet hub: one address for a team, many Macs behind it.
//!
//! Each Mac keeps serving its own browser page on its loopback port and connects out to the hub
//! with [`tether_hub_link::Connector`]. The hub shows the team a list of the Macs and their
//! devices, and passes a member's requests for `/h/<id>/…` to Mac `<id>`'s page over circuits
//! the Mac opens on request. The hub never reads the remote protocol: the encrypted session runs
//! between the browser and the Mac, and the hub forwards its ciphertext.
//!
//! The hub decides who is a member (invite links that give a session cookie) and which Macs may
//! connect (host tokens), and it delivers the page, so it is trusted with those; it never needs
//! a device's picture or input in the clear, and it keeps none of it. `docs/fleet.md` says more.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

pub mod admin;
mod control;
mod fleet;
mod http;
pub mod origin;
mod page;
pub mod secrets;
pub mod store;

pub use fleet::SESSION_LIFETIME;
pub use http::page_policy;
use origin::{Origin, OriginPolicy};
use store::StateDir;

/// The port the hub listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 48640;
/// The most connections served at once.
const MAX_CONNECTIONS: usize = 4096;
/// How long a client has to send a request's head.
const HEADER_TIMEOUT: Duration = Duration::from_secs(20);

static QUIET: AtomicBool = AtomicBool::new(false);

/// Writes a line to the hub's log (standard error). Never give it a token, cookie, invite
/// secret or pairing code.
pub fn log(message: &str) {
    if !QUIET.load(Ordering::Relaxed) {
        eprintln!(
            "{} {message}",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ")
        );
    }
}

/// Silences [`log`] for the whole process, for tests.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

/// How to run a hub.
#[derive(Clone, Debug)]
pub struct HubConfig {
    /// The address to listen on.
    pub listen: SocketAddr,
    /// The folder holding the hub's state (`hub.json`, `sessions.json`).
    pub state_dir: PathBuf,
    /// The address people open, such as `https://fleet.example.com`, when the hub is reached
    /// through a proxy that serves HTTPS. Without one, the hub answers only on loopback names.
    pub public_origin: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// Checks a configuration and returns the public origin it names.
pub fn check_config(config: &HubConfig) -> Result<Option<Origin>, StartError> {
    let public = match &config.public_origin {
        None => None,
        Some(text) => Some(Origin::parse(text).ok_or_else(|| {
            StartError::Config(format!(
                "“{text}” is not an origin. Give the address people open, such as https://fleet.example.com, without a path."
            ))
        })?),
    };
    if let Some(public) = &public
        && !public.secure
        && !origin::is_loopback_name(&public.host)
    {
        return Err(StartError::Config(
                "The public origin must use https://: invite links, cookies and the Macs' tokens would otherwise cross the network in the clear. Put a proxy that serves HTTPS in front of the hub.".into(),
            ));
    }
    if !config.listen.ip().is_loopback() && !public.as_ref().is_some_and(|public| public.secure) {
        return Err(StartError::Config(format!(
            "The hub would listen on {}, which other computers can reach, but it does not serve HTTPS itself. Put a proxy that serves HTTPS in front of it and give its address with --public-origin https://…, or listen on 127.0.0.1.",
            config.listen
        )));
    }
    Ok(public)
}

/// A running hub.
pub struct Hub {
    shared: Arc<fleet::Shared>,
    local: SocketAddr,
    accept: JoinHandle<()>,
    maintenance: JoinHandle<()>,
}

impl Hub {
    /// Checks the configuration, binds the address and starts serving.
    pub async fn start(config: HubConfig) -> Result<Self, StartError> {
        let public = check_config(&config)?;
        let state = StateDir::open(&config.state_dir)?;
        let listener = TcpListener::bind(config.listen).await?;
        let local = listener.local_addr()?;
        // Remembered for the links `host add` and `invite add` print.
        let opened = match &public {
            Some(public) => public.serialized(),
            None => format!("http://localhost:{}", local.port()),
        };
        state.update(|fleet| {
            fleet.public_origin = Some(opened);
            Ok::<_, io::Error>(())
        })?;
        let shared = Arc::new(fleet::Shared::new(state, OriginPolicy::new(public))?);
        let accept = tokio::spawn(accept_loop(shared.clone(), listener));
        let maintenance = tokio::spawn({
            let shared = shared.clone();
            async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tokio::select! {
                        () = shared.shutdown.cancelled() => return,
                        _ = tick.tick() => {
                            shared.refresh();
                            shared.sweep();
                        }
                    }
                }
            }
        });
        log(&format!("the hub listens on {local}"));
        Ok(Self {
            shared,
            local,
            accept,
            maintenance,
        })
    }

    /// The address the hub listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Tells every Mac the hub is going away, closes every connection and stops listening.
    pub async fn shutdown(self) {
        self.shared.disconnect_all();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while self.shared.has_connections() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.shared.shutdown.cancel();
        let _ = self.accept.await;
        let _ = self.maintenance.await;
        log("the hub stopped");
    }
}

async fn accept_loop(shared: Arc<fleet::Shared>, listener: TcpListener) {
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, _) = tokio::select! {
            () = shared.shutdown.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(_) => {
                    // Out of descriptors, most likely: let some connections end.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
        };
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let shared = shared.clone();
        tokio::spawn(async move {
            let service = service_fn({
                let shared = shared.clone();
                move |request| http::handle(shared.clone(), request)
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .max_buf_size(64 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades();
            tokio::pin!(connection);
            tokio::select! {
                _ = connection.as_mut() => {}
                () = shared.shutdown.cancelled() => {}
            }
            drop(permit);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(listen: &str, public: Option<&str>) -> HubConfig {
        HubConfig {
            listen: listen.parse().unwrap(),
            state_dir: PathBuf::from("/nonexistent"),
            public_origin: public.map(str::to_owned),
        }
    }

    #[test]
    fn refuses_to_listen_openly_without_https() {
        assert!(check_config(&config("127.0.0.1:48640", None)).is_ok());
        assert!(check_config(&config("[::1]:48640", None)).is_ok());
        assert!(check_config(&config("0.0.0.0:48640", None)).is_err());
        assert!(check_config(&config("0.0.0.0:48640", Some("http://fleet.example.com"))).is_err());
        assert!(check_config(&config("0.0.0.0:48640", Some("http://localhost:48640"))).is_err());
        assert!(check_config(&config("0.0.0.0:48640", Some("https://fleet.example.com"))).is_ok());
        assert!(
            check_config(&config(
                "127.0.0.1:48640",
                Some("https://fleet.example.com/x")
            ))
            .is_err()
        );
    }
}
