//! Tether's network capture engine: an intercepting (MITM) HTTP/HTTPS proxy per device and the
//! record of what went through it, for the app's network inspector and agent tools.
//!
//! - [`Engine`], [`EngineConfig`]: start and stop a device's proxy, read what it recorded,
//!   export HAR and `curl`, and get Tether's root certificate.
//! - [`model`]: requests, bodies, events and capture status.
//! - [`policy`]: which clients the proxy serves and where they may connect.
//! - [`ProxyCredentials`]: the user name and password a proxy on the network can ask for.
//! - [`conditions`]: slow, unreliable or offline network conditions for a device's traffic.
//!
//! Each device gets its own listener, so every request belongs to the device whose port it
//! arrived on. HTTPS is read by answering with certificates signed by a root certificate kept
//! in the data directory; a device has to trust that root. Hosts that refuse it, that pin, or
//! that are on the pass-through list go through unread as `tunnel` entries.

mod ca;
pub mod conditions;
mod decode;
mod device;
mod engine;
mod export;
pub mod model;
pub mod policy;
mod proxy;
mod setup;
mod store;

use std::io;
use std::path::{Path, PathBuf};

pub use conditions::Conditions;
pub use engine::{DEFAULT_PASS_THROUGH, Engine, EngineConfig, StatusUpdates};
pub use model::{
    Bind, Body, BodyPart, CaptureStatus, CertificateTrust, Event, Header, Request, RequestKind,
    RequestState,
};
pub use proxy::gate::ProxyCredentials;
pub use store::EventStream;

/// What can go wrong, in words a person can act on.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Couldn't use {path}: {source}")]
    DataDir { path: PathBuf, source: io::Error },
    #[error("Couldn't make Tether's certificate: {0}")]
    Certificate(String),
    #[error("Couldn't open port {port} for the proxy: {source}")]
    Port { port: u16, source: io::Error },
    #[error("Couldn't set up TLS: {0}")]
    Tls(String),
    #[error("Request {0} is not recorded.")]
    UnknownRequest(u64),
    #[error("Network conditions apply only while capture is on; start capture first.")]
    NotCapturing,
    #[error("{0}")]
    InvalidConditions(String),
}

impl Error {
    pub(crate) fn data_dir(path: &Path, source: io::Error) -> Self {
        Error::DataDir {
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn cert(e: rcgen::Error) -> Self {
        Error::Certificate(e.to_string())
    }

    pub(crate) fn port(port: u16) -> impl FnOnce(io::Error) -> Self {
        move |source| Error::Port { port, source }
    }
}
