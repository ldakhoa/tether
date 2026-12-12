//! `tether-hub`: runs a fleet hub and manages its Macs and invites.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use tether_hub::admin::{self, AdminError};
use tether_hub::store::StateDir;
use tether_hub::{DEFAULT_PORT, Hub, HubConfig, default_web_root, log};

const USAGE: &str = "\
tether-hub: one address for a team, many Macs behind it.

Usage:
  tether-hub serve [--listen <address>] [--public-origin https://fleet.example.com]
                   [--web-root <folder>]
  tether-hub host add <name>        Add a Mac and print its token (shown once)
  tether-hub host list
  tether-hub host remove <name>     Remove a Mac; a connected one is disconnected
  tether-hub invite add <name>      Add an invite and print its join link (shown once)
  tether-hub invite list
  tether-hub invite remove <name>   Remove an invite; its members are signed out

Every command takes --state-dir <folder> (default: $TETHER_HUB_STATE_DIR, else
$XDG_STATE_HOME/tether-hub, else ~/.local/state/tether-hub). Changes apply to a running hub
at once.

serve listens on 127.0.0.1:48640 unless told otherwise. To let other computers reach it, put a
proxy that serves HTTPS in front of it and give the address people open with --public-origin.

serve takes Tether's browser page from --web-root, else $TETHER_HUB_WEB_ROOT, else web/ beside
the bin/ folder tether-hub is in. `make standalone-web` builds it into build/standalone/web.
Without the page the hub lists the Macs but cannot open them.
";

struct Options {
    words: Vec<String>,
    state_dir: Option<PathBuf>,
    listen: Option<String>,
    public_origin: Option<String>,
    web_root: Option<PathBuf>,
}

fn parse(arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        words: Vec::new(),
        state_dir: None,
        listen: None,
        public_origin: None,
        web_root: None,
    };
    let mut arguments = arguments.peekable();
    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (argument.clone(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| arguments.next())
                .ok_or_else(|| format!("{name} needs a value."))
        };
        match flag.as_str() {
            "--state-dir" => options.state_dir = Some(PathBuf::from(value("--state-dir")?)),
            "--listen" => options.listen = Some(value("--listen")?),
            "--public-origin" => options.public_origin = Some(value("--public-origin")?),
            "--web-root" => options.web_root = Some(PathBuf::from(value("--web-root")?)),
            "-h" | "--help" => options.words = vec!["help".into()],
            flag if flag.starts_with("--") => return Err(format!("Unknown option {flag}.")),
            _ => options.words.push(argument),
        }
    }
    Ok(options)
}

fn default_state_dir() -> Option<PathBuf> {
    let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(folder) = variable("TETHER_HUB_STATE_DIR") {
        return Some(folder.into());
    }
    if let Some(folder) = variable("XDG_STATE_HOME") {
        return Some(PathBuf::from(folder).join("tether-hub"));
    }
    variable("HOME").map(|home| PathBuf::from(home).join(".local/state/tether-hub"))
}

fn listen_address(text: Option<&str>) -> Result<SocketAddr, String> {
    let Some(text) = text else {
        return Ok(SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)));
    };
    if let Ok(address) = text.parse() {
        return Ok(address);
    }
    // A port alone, or a loopback name with a port.
    if let Ok(port) = text.parse::<u16>() {
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    if let Some(port) = text
        .strip_prefix("localhost:")
        .and_then(|port| port.parse().ok())
    {
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    Err(format!(
        "“{text}” is not an address to listen on, such as 127.0.0.1:{DEFAULT_PORT} or 0.0.0.0:{DEFAULT_PORT}."
    ))
}

/// Where the fleet is opened, for the links the commands print.
fn opened_origin(state: &StateDir) -> String {
    state
        .load()
        .ok()
        .and_then(|fleet| fleet.public_origin)
        .unwrap_or_else(|| format!("http://localhost:{DEFAULT_PORT}"))
}

fn admin_error(error: AdminError) -> String {
    error.to_string()
}

async fn serve(options: &Options, state_dir: PathBuf) -> Result<(), String> {
    let config = HubConfig {
        listen: listen_address(options.listen.as_deref())?,
        state_dir,
        public_origin: options.public_origin.clone(),
        web_root: options
            .web_root
            .clone()
            .or_else(|| default_web_root(std::env::current_exe().ok().as_deref())),
    };
    let hub = Hub::start(config)
        .await
        .map_err(|error| error.to_string())?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|error| error.to_string())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    log("stopping");
    hub.shutdown().await;
    Ok(())
}

fn run_admin(words: &[&str], state: &StateDir) -> Result<(), String> {
    match words {
        ["host", "add", name @ ..] if !name.is_empty() => {
            let (record, token) = admin::add_host(state, &name.join(" ")).map_err(admin_error)?;
            let origin = opened_origin(state);
            println!("Added the Mac “{}” as {}.", record.name, record.id);
            println!();
            println!("Its token, shown only this once:");
            println!();
            println!("  {token}");
            println!();
            println!("Keep it in a file only you can read on that Mac. For now the Mac connects");
            println!("with the development connector, from a checkout of Tether's Core folder:");
            println!();
            println!(
                "  cargo run -p tether-hub-link --example connect -- --hub {origin} --token-file <file> --page 127.0.0.1:<browser page port>"
            );
            Ok(())
        }
        ["host", "list"] => {
            let fleet = admin::fleet(state).map_err(|error| error.to_string())?;
            if fleet.hosts.is_empty() {
                println!("No Macs. Add one with: tether-hub host add <name>");
            }
            for host in fleet.hosts {
                println!("{}\t{}", host.id, host.name);
            }
            Ok(())
        }
        ["host", "remove", name @ ..] if !name.is_empty() => {
            let record = admin::remove_host(state, &name.join(" ")).map_err(admin_error)?;
            println!(
                "Removed the Mac “{}”. Its token no longer works.",
                record.name
            );
            Ok(())
        }
        ["invite", "add", name @ ..] if !name.is_empty() => {
            let (record, secret) =
                admin::add_invite(state, &name.join(" ")).map_err(admin_error)?;
            let origin = opened_origin(state);
            println!("Added the invite “{}” as {}.", record.name, record.id);
            println!();
            println!("Its join link, shown only this once. Anyone who opens it joins the fleet:");
            println!();
            println!("  {origin}/join#{secret}");
            Ok(())
        }
        ["invite", "list"] => {
            let fleet = admin::fleet(state).map_err(|error| error.to_string())?;
            if fleet.invites.is_empty() {
                println!("No invites. Add one with: tether-hub invite add <name>");
            }
            for invite in fleet.invites {
                println!("{}\t{}", invite.id, invite.name);
            }
            Ok(())
        }
        ["invite", "remove", name @ ..] if !name.is_empty() => {
            let record = admin::remove_invite(state, &name.join(" ")).map_err(admin_error)?;
            println!(
                "Removed the invite “{}”. Everyone who joined with it is signed out.",
                record.name
            );
            Ok(())
        }
        _ => Err(format!("Unknown command.\n\n{USAGE}")),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let words: Vec<&str> = options.words.iter().map(String::as_str).collect();
    if words.is_empty() || words == ["help"] {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let Some(state_dir) = options.state_dir.clone().or_else(default_state_dir) else {
        eprintln!("Give a folder for the hub's state with --state-dir.");
        return ExitCode::from(2);
    };
    let result = if words == ["serve"] {
        serve(&options, state_dir).await
    } else {
        match StateDir::open(&state_dir) {
            Ok(state) => run_admin(&words, &state),
            Err(error) => Err(format!(
                "Could not open the state folder {}: {error}",
                state_dir.display()
            )),
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
