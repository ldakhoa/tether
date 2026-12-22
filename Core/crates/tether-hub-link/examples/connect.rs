//! A development connector: links one browser page on this Mac to a fleet hub, with stand-in
//! answers in place of Tether's own (a fixed device list, and pairing codes read from a file or
//! given once).
//!
//! ```sh
//! cargo run -p tether-hub-link --example connect -- \
//!   --hub http://localhost:48640 --token-file hub-token --page 127.0.0.1:48635 \
//!   --code-file pairing-code --device "FAKE-IPHONE|Demo iPhone|iOS"
//! ```
//!
//! `--token-file` (or `--token`, or `TETHER_HUB_TOKEN`) gives the token `tether-hub host add`
//! printed. `--code-file` names the file a demo host writes its current pairing code to
//! (`tether-remote-host --demo --browser <port> --pair --code-file <file>`); `--code` gives one
//! code instead. `--device "id|name|platform"` may be repeated.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tether_hub_link::{Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus};

struct StandIn {
    devices: Vec<DeviceSummary>,
    code_file: Option<PathBuf>,
    code: Option<String>,
}

#[async_trait]
impl HostActions for StandIn {
    async fn start_pairing(
        &self,
        requester: &str,
        _member: Option<tether_hub_link::MemberRef>,
    ) -> Result<String, String> {
        eprintln!("pairing asked for by {requester}");
        if let Some(path) = &self.code_file {
            // The demo host writes a new code when pairing starts; give it a moment to appear.
            for _ in 0..20 {
                if let Ok(text) = std::fs::read_to_string(path) {
                    let code = text.trim().to_owned();
                    if !code.is_empty() {
                        return Ok(code);
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            return Err("The demo host has not written a pairing code.".into());
        }
        self.code
            .clone()
            .ok_or_else(|| "This connector was started without a pairing code.".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        self.devices.clone()
    }
}

fn device(text: &str) -> Result<DeviceSummary, String> {
    let mut parts = text.split('|');
    let (Some(id), Some(name), Some(platform), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(format!("“{text}” is not id|name|platform."));
    };
    Ok(DeviceSummary {
        id: id.into(),
        name: name.into(),
        kind: if platform == "android" {
            "emulator"
        } else {
            "simulator"
        }
        .into(),
        platform: platform.into(),
        os_version: None,
        worker_image: None,
        service_tier: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    })
}

fn options() -> Result<(ConnectorConfig, StandIn), String> {
    let mut hub = None;
    let mut page = None;
    let mut token = std::env::var("TETHER_HUB_TOKEN").ok();
    let mut stand_in = StandIn {
        devices: Vec::new(),
        code_file: None,
        code: None,
    };
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{argument} needs a value."))
        };
        match argument.as_str() {
            "--hub" => hub = Some(value()?),
            "--page" => page = Some(value()?),
            "--token" => token = Some(value()?),
            "--token-file" => {
                let path = value()?;
                token = Some(
                    std::fs::read_to_string(&path)
                        .map_err(|error| format!("Could not read {path}: {error}"))?
                        .trim()
                        .to_owned(),
                );
            }
            "--code-file" => stand_in.code_file = Some(value()?.into()),
            "--code" => stand_in.code = Some(value()?),
            "--device" => stand_in.devices.push(device(&value()?)?),
            other => return Err(format!("Unknown option {other}.")),
        }
    }
    if stand_in.devices.is_empty() {
        stand_in
            .devices
            .push(device("FAKE-IPHONE|Demo iPhone|iOS")?);
    }
    let hub = hub.ok_or("Give the hub's address with --hub.")?;
    let page: SocketAddr = page
        .ok_or("Give the browser page's address with --page, such as 127.0.0.1:48635.")?
        .parse()
        .map_err(|_| "--page takes an address such as 127.0.0.1:48635.".to_owned())?;
    let token =
        token.ok_or("Give the Mac's token with --token-file, --token or TETHER_HUB_TOKEN.")?;
    Ok((ConnectorConfig::new(hub, token, page), stand_in))
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let (config, stand_in) = match options() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::from(2);
        }
    };
    let connector = match Connector::start(config, Arc::new(stand_in)) {
        Ok(connector) => connector,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let mut status = connector.subscribe();
    loop {
        let current = status.borrow_and_update().clone();
        match &current {
            LinkStatus::Connecting => eprintln!("connecting"),
            LinkStatus::Connected { host_id, host_name } => {
                eprintln!("connected as {host_name} ({host_id})");
            }
            LinkStatus::Rejected { reason, retry_in } => {
                eprintln!(
                    "rejected: {reason} (trying again in {}s)",
                    retry_in.as_secs()
                );
            }
            LinkStatus::Disconnected { reason, retry_in } => {
                eprintln!(
                    "disconnected: {reason} (trying again in {:.1}s)",
                    retry_in.as_secs_f32()
                );
            }
            LinkStatus::Stopped => break,
        }
        tokio::select! {
            changed = status.changed() => if changed.is_err() { break },
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    connector.stop().await;
    std::process::ExitCode::SUCCESS
}
