//! The browser page of this host: where its files are, and what the terminal says about it.
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tether_core::model::DeviceResult;
use tether_mcp::AppIdentity;
use tether_web_host::{
    Access, AgentSetup, LiveScreen, Page, PageOptions, Picture, Pixels, Screens,
};
use tether_x86sim::LocalSimulators;
use tether_x86sim::ring::Ring;

use crate::options::{Wanted, Web};

/// What x86sim has no way to do, so the page does not offer it. Agents get the reason instead.
const UNAVAILABLE: &[&str] = &[
    "build_shared_cache",
    "clear_contacts",
    "clear_notifications",
    "clear_photos",
    "get_camera_feed",
    "import_contacts",
    "list_cameras",
    "list_contacts",
    "list_notifications",
    // Only its slow animations work, and the page has a switch for those among the settings.
    "set_ca_debug",
    "set_camera_feed",
    "simulate_media",
    "split_view",
];

/// Opens the page's port, or returns `None` when there is no page to serve and none was asked for.
pub async fn open(web: &Web, executable: &Path, scratch: PathBuf) -> Result<Option<Page>, String> {
    let installed = || {
        let folder = executable.parent()?.parent()?.join("web");
        folder.join("index.html").is_file().then_some(folder)
    };
    let root = match (&web.root, web.wanted) {
        (_, Wanted::No) => return Ok(None),
        (Some(named), _) if !named.join("index.html").is_file() => {
            return Err(format!("{} has no index.html.", named.display()));
        }
        (Some(named), _) => Some(named.clone()),
        (None, _) if web.api_only => None,
        (None, wanted) => match installed() {
            Some(folder) => Some(folder),
            None if wanted == Wanted::IfInstalled => return Ok(None),
            None => {
                return Err("The browser page is not installed beside this program. Name its folder with --web-root, or leave it out with --no-web.".into());
            }
        },
    };
    Page::bind(PageOptions {
        root,
        port: web.port(),
        allowed_hosts: web.hosts.clone(),
        host_name: computer_name(),
        scratch,
        unavailable: UNAVAILABLE.to_vec(),
    })
    .await
    .map(Some)
}

/// How the page tells a person to connect an agent to this host.
pub fn agent_setup(executable: &Path, socket: &Path, identity: &AppIdentity) -> AgentSetup {
    let helper = executable.with_file_name("tether-mcp");
    let own = tether_mcp::socket_path(identity, |key| {
        (key == "HOME")
            .then(|| std::env::var("HOME").ok())
            .flatten()
    });
    let environment = (own != socket)
        .then(|| {
            (
                tether_mcp::SOCKET_ENVIRONMENT_KEY.to_owned(),
                socket.display().to_string(),
            )
        })
        .into_iter()
        .collect();
    AgentSetup {
        address: socket.display().to_string(),
        helper: helper.display().to_string(),
        environment,
    }
}

/// Prints where the page is, with a private link when one was asked for.
pub fn announce(access: &Access, web: &Web, as_json: bool) -> Result<(), String> {
    let service = if web.api_only {
        "Browser endpoints"
    } else {
        "Browser page"
    };
    let address = access.address();
    if !web.pair {
        if as_json {
            println!("{}", json!({"event": "web", "url": address}));
        } else {
            println!("{service}: {address}");
        }
        return Ok(());
    }
    let link = access.link()?;
    let code = link.rsplit_once("#pair=").map_or("", |(_, code)| code);
    if as_json {
        let port = access.port().to_string();
        println!(
            "{}",
            json!({"event": "pairing", "url": link, "code": code, "port": port})
        );
        return Ok(());
    }
    let how = if web.api_only {
        format!("{service} at {address}. Paste {code} on the separately hosted page.")
    } else {
        format!("Open {link} to pair.")
    };
    println!(
        "{how} Keep this link private. It works until the server stops or five attempts fail."
    );
    Ok(())
}

/// Whether somebody can answer questions where this host runs.
pub fn attended(detached: bool) -> bool {
    !detached && std::io::stdin().is_terminal()
}

fn computer_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Linux".into())
}

/// The live displays of the running simulators.
pub struct SimulatorScreens(pub Option<Arc<LocalSimulators>>);

#[async_trait]
impl Screens for SimulatorScreens {
    async fn open(&self, device_id: &str) -> Option<Arc<dyn LiveScreen>> {
        let ring = self.0.as_ref()?.screen(device_id).await?;
        Some(Arc::new(SimulatorScreen(ring)))
    }
}

struct SimulatorScreen(Arc<Ring>);

/// A picture that is older than this shows because nothing moves, not because it is late.
const LATE: Duration = Duration::from_secs(1);

#[async_trait]
impl LiveScreen for SimulatorScreen {
    async fn next(&self, after: u64) -> DeviceResult<Picture> {
        let frame = self.0.next(after).await?;
        Ok(Picture {
            sequence: frame.sequence,
            age: if frame.age < LATE {
                frame.age
            } else {
                Duration::ZERO
            },
            pixels: Pixels::Bgra {
                width: frame.width,
                height: frame.height,
                stride: frame.stride,
                rows: frame.rows,
            },
        })
    }
}
