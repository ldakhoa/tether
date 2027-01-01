//! Tether's browser page on a host that is not a Mac. It serves the files of the page the Mac app
//! also serves (`Packages/TetherRemote/Web`), and answers that page over a WebSocket: pairing, the
//! device list, a live picture, input, and the tools its panels call.
//!
//! The page speaks the protocol of the `tether-remote` crate, which also encrypts it. The tools are
//! [`tether_core::tools::remote`], so a browser may call here what it may call on a Mac, and
//! nothing else.
//!
//! The server listens on this computer only. A browser on another machine reaches it through an
//! SSH forward, or through a proxy whose host name the person allowed.

mod access;
mod client;
mod downloads;
mod feed;
mod http;
mod map;
mod screen;
mod stream;
mod tools;
mod uploads;

use std::path::PathBuf;
use std::sync::Arc;

use tether_core::tools::ToolHost;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

pub use access::Access;
pub use feed::{AgentSetup, Feed};
pub use screen::{LiveScreen, Picture, Pixels, Screens};

/// The port the page is at unless the person names another, as on a Mac.
pub const DEFAULT_PORT: u16 = 48632;

pub struct PageOptions {
    /// The folder with the built page. `None` serves only the endpoints, for a page that another
    /// web server has.
    pub root: Option<PathBuf>,
    /// 0 takes any free port.
    pub port: u16,
    /// Host names a proxy on this computer may use for the page, besides localhost.
    pub allowed_hosts: Vec<String>,
    /// This computer's name, which the page shows.
    pub host_name: String,
    /// A private folder for uploads on their way to a device.
    pub scratch: PathBuf,
    /// Tools this host offers agents but can do on none of its devices. The page leaves out what
    /// needs them.
    pub unavailable: Vec<&'static str>,
}

/// The page's server. It has its port from [`Page::bind`] on and answers once [`Page::serve`]
/// gave it the devices.
pub struct Page {
    listener: TcpListener,
    access: Arc<Access>,
    options: PageOptions,
}

impl Page {
    pub async fn bind(options: PageOptions) -> Result<Self, String> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, options.port))
            .await
            .map_err(|error| {
                format!(
                    "The browser page cannot use port {}: {error}. Choose another with --web-port, or leave the page out with --no-web.",
                    options.port
                )
            })?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let access = Access::new(port, &options.allowed_hosts)?;
        Ok(Self {
            listener,
            access: Arc::new(access),
            options,
        })
    }

    /// Who may use the page. It is also the [`tether_core::browser_host::BrowserHost`] that
    /// `tether remote` and `start_browser_pairing` talk to.
    pub fn access(&self) -> Arc<Access> {
        self.access.clone()
    }

    /// Answers browsers until `stop`, and says goodbye to them then.
    pub async fn serve(
        self,
        host: Arc<ToolHost>,
        feed: Arc<Feed>,
        screens: Arc<dyn Screens>,
        stop: CancellationToken,
    ) {
        let server = Arc::new(Server {
            devices: client::Devices::following(&host, stop.clone()),
            access: self.access,
            options: self.options,
            host,
            feed,
            screens,
            downloads: downloads::Downloads::default(),
            stop,
        });
        http::listen(server, self.listener).await;
    }
}

/// What every connection shares.
struct Server {
    access: Arc<Access>,
    options: PageOptions,
    host: Arc<ToolHost>,
    feed: Arc<Feed>,
    screens: Arc<dyn Screens>,
    devices: client::Devices,
    downloads: downloads::Downloads,
    stop: CancellationToken,
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
