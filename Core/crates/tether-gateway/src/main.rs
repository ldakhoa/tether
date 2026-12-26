//! `tether-gateway --hub <origin> [--listen 127.0.0.1:4310] [--idle 240]`

use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use tether_gateway::{Gateway, Hub};

const USAGE: &str = "Usage: tether-gateway --hub <origin> [--listen 127.0.0.1:4310] [--idle 240]

Lets a device tool that speaks its own remote protocol use the devices of a Tether fleet. Callers
send their own device token of the hub; the gateway has none. A device goes back to the fleet when
its session is closed, or after --idle seconds without a command.";

fn settings() -> Result<(SocketAddr, Hub, Duration), String> {
    let mut listen = String::from("127.0.0.1:4310");
    let mut idle = String::from("240");
    let mut hub = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(option) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{option} needs a value."))
        };
        match option.as_str() {
            "--hub" => hub = Some(value()?),
            "--listen" => listen = value()?,
            "--idle" => idle = value()?,
            _ => return Err(format!("There is no option {option}.\n\n{USAGE}")),
        }
    }
    let hub = Hub::new(&hub.ok_or(USAGE)?)?;
    let listen = listen
        .parse()
        .map_err(|_| "--listen needs an address and a port, such as 127.0.0.1:4310.")?;
    let idle = (idle.parse::<u64>().ok())
        .filter(|seconds| (10..=3600).contains(seconds))
        .ok_or("--idle needs 10 to 3600 seconds.")?;
    Ok((listen, hub, Duration::from_secs(idle)))
}

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args().skip(1).any(|word| word == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let started = match settings() {
        Ok((listen, hub, idle)) => {
            (Gateway::start(listen, hub, idle).await).map_err(|e| e.to_string())
        }
        Err(sentence) => Err(sentence),
    };
    match started {
        Ok(gateway) => {
            println!("The gateway answers at http://{}", gateway.address());
            let _ = tokio::signal::ctrl_c().await;
            ExitCode::SUCCESS
        }
        Err(sentence) => {
            eprintln!("tether-gateway: {sentence}");
            ExitCode::FAILURE
        }
    }
}
