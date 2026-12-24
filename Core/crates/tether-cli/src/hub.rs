//! `tether hub`: the fleet hub's commands, the same as `tether-hub`'s (`tether_hub::command`), and
//! `tether hub serve --join`, which runs a hub and joins this Mac to it in one command.
//!
//! With `--join`, this process runs the hub and starts `tether-daemon` as `tether serve --hub`
//! would, joined to it with this Mac's host token. The token is made once and kept in the hub's
//! state folder, in a file only its owner can read (`tether_hub::admin::local_host`); the daemon
//! reads it from there, so it is never printed, never an argument and never in the daemon's
//! environment. Stopping stops the daemon first and the hub last, so members see the Mac leave
//! before the hub goes away.

use std::io;
use std::net::SocketAddr;
use std::path::Path;

use serde_json::json;
use tether_hub::admin;
use tether_hub::command::{self, Command, Settings, StopSignals};
use tether_hub::init::Front;
use tether_mcp::SOCKET_ENVIRONMENT_KEY;
use tether_service::Kind;

use crate::app::{Machine, shell_word};
use crate::render::print_json;
use crate::serve;
use crate::session::{Failure, Options, exit};

const PROGRAM: &str = "tether hub";
/// The name of the invite `--join` makes when the hub has none.
const FIRST_INVITE: &str = "First invite";
/// The variable a daemon would otherwise read a host token from; never passed on.
const HUB_TOKEN_VARIABLE: &str = "TETHER_HUB_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub command: Command,
    /// What the options gave; the environment fills the rest when the command runs.
    pub settings: Settings,
    /// `serve --join`: also join this Mac to the hub, served with these `tether serve` options.
    pub mac: Option<Box<serve::Request>>,
    /// With `--join`: the name this Mac gets in the hub when it is added.
    pub name: Option<String>,
}

pub fn run(request: &Request, options: &Options, json_output: bool) -> i32 {
    let settings = request
        .settings
        .clone()
        .with_environment(|name| std::env::var(name).ok());
    // Before there is a runtime: installing a service asks the new hub on one of its own.
    if let Command::Init(init) = &request.command {
        if json_output {
            eprintln!("tether: --json does not go with init.");
            return exit::USAGE;
        }
        let front = Front {
            program: PROGRAM,
            joins: cfg!(target_os = "macos"),
            install: &|words| crate::service::run(words, Some(Kind::Hub)),
        };
        return match tether_hub::init::run(init, &settings, &front, &mut io::stdout()) {
            Ok(()) => exit::OK,
            Err(problem) => {
                eprintln!("tether: {}", problem.message());
                problem.status()
            }
        };
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("tether: {error}");
            return exit::FAILED;
        }
    };
    let result = if let Some(mac) = &request.mac {
        runtime.block_on(serve_and_join(
            request,
            mac,
            &settings,
            options,
            json_output,
        ))
    } else if let Command::Administration { command, .. } = &request.command {
        runtime
            .block_on(tether_hub::administration::command::run(
                command,
                &settings,
                json_output,
                &mut io::stdout(),
            ))
            .map_err(|failure| {
                let code = if failure.usage {
                    exit::USAGE
                } else {
                    exit::FAILED
                };
                Failure::new(code, failure.message)
            })
    } else {
        // Hub diagnostics follow the global --json.
        let mut command = request.command.clone();
        if let Command::Status { json }
        | Command::Logs { json, .. }
        | Command::Config(command::Config::List { json })
        | Command::Usage { json, .. }
        | Command::Component { json, .. }
        | Command::HostUpdate { json, .. }
        | Command::Access { json, .. } = &mut command
        {
            *json = json_output;
        }
        runtime
            .block_on(command::run(
                &command,
                &settings,
                PROGRAM,
                &mut io::stdout(),
            ))
            .map_err(|message| Failure::new(exit::FAILED, message))
    };
    match result {
        Ok(()) => exit::OK,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            failure.code
        }
    }
}

fn failed(message: impl ToString) -> Failure {
    Failure::new(exit::FAILED, message.to_string())
}

async fn serve_and_join(
    request: &Request,
    mac: &serve::Request,
    settings: &Settings,
    options: &Options,
    json_output: bool,
) -> Result<(), Failure> {
    let mut stop = StopSignals::new().map_err(failed)?;
    let machine = Machine::live(options);
    let daemon = serve::find_daemon(&machine.executable, |key| std::env::var(key).ok());
    // Refuse before making or starting anything when this Mac already serves, or cannot.
    let mac = &serve::with_settings(&serve::Request {
        hub: Some(String::new()),
        ..mac.clone()
    })?;
    serve::plan(mac, json_output, &machine, daemon.clone())?;

    // The settings file counts here too, such as its public origin.
    let settings = &settings.clone().with_file().map_err(failed)?;
    let state = settings.open_state().map_err(failed)?;
    let name = request.name.clone().unwrap_or_else(mac_name);
    let local = admin::local_host(&state, &name).map_err(failed)?;
    let executable = std::env::current_exe().ok();
    let hub = command::start(settings, executable.as_deref())
        .await
        .map_err(failed)?;
    let listening = hub.local_addr();
    let joined = async {
        let token_file = local.token_file.to_string_lossy().into_owned();
        let planned = serve::plan(
            &serve::Request {
                hub: Some(join_address(listening, settings.get("public-origin"))),
                hub_token_file: Some(token_file),
                ..mac.clone()
            },
            json_output,
            &machine,
            daemon,
        )?;
        for note in &planned.notes {
            eprintln!("tether: {note}");
        }
        let fleet = admin::fleet(&state).map_err(failed)?;
        let invite = if !fleet.has_accounts() && fleet.invites.is_empty() {
            Some(admin::add_invite(&state, FIRST_INVITE).map_err(failed)?)
        } else {
            None
        };
        let origin = command::opened_origin(&state);
        let hints = Hints {
            state_dir: request.settings.state_dir.as_deref(),
            loopback_only: loopback_only(listening, settings),
        };
        if json_output {
            print_json(&json!({
                "event": "hub_serving",
                "address": origin,
                "listen": listening.to_string(),
                "state_dir": state.path(),
            }));
            print_json(&json!({
                "event": "hub_this_mac",
                "id": local.record.id,
                "name": local.record.name,
                "added": local.added,
                "token_file": local.token_file,
                "grants": command::grants("this Mac"),
            }));
            if let Some((record, secret)) = &invite {
                print_json(&json!({
                    "event": "hub_invite",
                    "name": record.name,
                    "link": format!("{origin}/join#{secret}"),
                }));
            }
        } else {
            print!("{}", started_text(&origin, &local, invite.as_ref(), &hints));
        }

        let mut child = tokio::process::Command::new(&planned.program)
            .env_remove("TETHER_HUB_ADMIN_PASSWORD")
            .env_remove("TETHER_HUB_ADMIN_EMAIL")
            .args(&planned.arguments)
            .envs(planned.environment.iter().map(|(key, value)| (key, value)))
            .env(SOCKET_ENVIRONMENT_KEY, &machine.socket)
            .env(serve::SUPERVISOR_VARIABLE, std::process::id().to_string())
            .env_remove(HUB_TOKEN_VARIABLE)
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                failed(format!(
                    "could not start {}: {error}",
                    planned.program.display()
                ))
            })?;
        tokio::select! {
            () = stop.recv() => {
                serve::stop_daemon(&mut child).await;
                Ok(())
            }
            status = child.wait() => serve::daemon_exited(status),
        }
    }
    .await;
    // The Mac has left by now: the hub goes last.
    hub.shutdown().await;
    if json_output {
        print_json(&json!({"event": "hub_closed"}));
    }
    joined
}

/// The address the daemon joins: the hub over loopback when it listens there or everywhere,
/// else its public origin (which a hub listening elsewhere must have).
fn join_address(listening: SocketAddr, public_origin: Option<&str>) -> String {
    if listening.ip().is_loopback() || listening.ip().is_unspecified() {
        format!("http://{}", command::local_address(listening))
    } else {
        public_origin.unwrap_or_default().to_owned()
    }
}

/// Whether nothing else can reach the hub: it opens HTTPS (`--https`) or a tunnel (`--tunnel`)
/// itself while its HTTP address stays on loopback.
fn loopback_only(listening: SocketAddr, settings: &Settings) -> bool {
    listening.ip().is_loopback()
        && settings.get("https").is_none()
        && settings.get("tunnel").is_none()
}

/// How the printed commands reach the same hub.
struct Hints<'a> {
    /// The state folder an option gave, which the printed commands must give too.
    state_dir: Option<&'a Path>,
    loopback_only: bool,
}

fn started_text(
    origin: &str,
    local: &admin::LocalHost,
    invite: Option<&(tether_hub::store::InviteRecord, String)>,
    hints: &Hints,
) -> String {
    let state = hints
        .state_dir
        .map(|folder| format!(" --state-dir {}", shell_word(&folder.to_string_lossy())))
        .unwrap_or_default();
    let mut text = format!("Fleet hub: {origin}\n");
    if local.added {
        text += &format!(
            "This Mac joins it as “{}”, added now. Its token is kept in {}, which only you can read.\n",
            local.record.name,
            local.token_file.display()
        );
    } else {
        text += &format!("This Mac joins it as “{}”.\n", local.record.name);
    }
    text += &command::grants("this Mac");
    text += "\n\n";
    if let Some((record, secret)) = invite {
        text += &format!(
            "The join link of the hub's first invite, “{}”, shown only this once. Anyone who opens it joins the fleet:\n\n  {origin}/join#{secret}\n\n",
            record.name
        );
    }
    text += &format!("More invites: {PROGRAM} invite add <name>{state}\n");
    if hints.loopback_only {
        text += "The hub listens on loopback, so only this Mac can reach it. For other Macs and people, serve it through an HTTPS proxy with --listen and --public-origin (docs/fleet-hub.md).\n";
    } else {
        text += &format!(
            "Other Macs: {PROGRAM} host add <name>{state}, then on that Mac:\n  tether serve --hub {origin} --hub-token-file <file>\n"
        );
    }
    text += "Control-C stops this Mac's link, then the hub.\n\n";
    text
}

/// This Mac's name as Sharing settings shows it, else its host name, for the hub's list.
pub(crate) fn mac_name() -> String {
    let computer = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok());
    let host = || {
        let mut buffer = [0u8; 256];
        // SAFETY: the buffer is writable for its whole length, which is what is passed.
        let result = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
        (result == 0).then(|| {
            let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(0);
            let name = String::from_utf8_lossy(&buffer[..end]).into_owned();
            name.trim_end_matches(".local").to_owned()
        })
    };
    computer
        .map(|name| name.trim().to_owned())
        .filter(|name| tether_hub::store::slug(name).is_some())
        .or_else(|| host().filter(|name| tether_hub::store::slug(name).is_some()))
        .unwrap_or_else(|| "This Mac".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tether_hub::store::{HostRecord, InviteRecord};

    fn local(added: bool) -> admin::LocalHost {
        admin::LocalHost {
            record: HostRecord {
                device_tags: Default::default(),
                drain_agents: false,
                id: "test-mac".into(),
                name: "Test Mac".into(),
                token_hash: String::new(),
                created_at: 0,
            },
            token_file: PathBuf::from("/Users/someone/.local/state/tether-hub/this-mac.token"),
            added,
        }
    }

    #[test]
    fn joins_over_loopback_unless_the_hub_listens_elsewhere() {
        assert_eq!(
            join_address("127.0.0.1:48640".parse().unwrap(), None),
            "http://127.0.0.1:48640"
        );
        assert_eq!(
            join_address(
                "0.0.0.0:48640".parse().unwrap(),
                Some("https://fleet.example.com")
            ),
            "http://127.0.0.1:48640"
        );
        assert_eq!(
            join_address("[::]:48640".parse().unwrap(), None),
            "http://[::1]:48640"
        );
        assert_eq!(
            join_address(
                "192.0.2.4:48640".parse().unwrap(),
                Some("https://fleet.example.com")
            ),
            "https://fleet.example.com"
        );
    }

    #[test]
    fn a_hub_with_its_own_way_in_is_not_on_loopback_only() {
        let loopback = "127.0.0.1:48640".parse().unwrap();
        let settings = Settings::default();
        assert!(loopback_only(loopback, &settings));
        assert!(!loopback_only("0.0.0.0:48640".parse().unwrap(), &settings));
        for (key, value) in [
            ("tunnel", "/etc/tether-hub/tunnel.json"),
            ("https", "10.0.0.12"),
        ] {
            let settings = Settings::default().with_option(key, value);
            assert!(!loopback_only(loopback, &settings), "{key}");
        }
    }

    #[test]
    fn says_what_joining_grants_and_shows_the_first_invite_once() {
        let invite = (
            InviteRecord {
                id: "first-invite".into(),
                name: "First invite".into(),
                secret_hash: String::new(),
                created_at: 0,
            },
            "SECRET".to_owned(),
        );
        let first = started_text(
            "http://localhost:48640",
            &local(true),
            Some(&invite),
            &Hints {
                state_dir: None,
                loopback_only: true,
            },
        );
        assert!(first.starts_with("Fleet hub: http://localhost:48640\n"));
        assert!(first.contains("“Test Mac”, added now"));
        assert!(first.contains(
            "Every member of the fleet can then pair a browser with this Mac without anyone at the Mac approving."
        ));
        assert!(first.contains("\n  http://localhost:48640/join#SECRET\n"));
        assert!(first.contains("More invites: tether hub invite add <name>\n"));
        assert!(first.contains("only this Mac can reach it"));

        let again = started_text(
            "https://fleet.example.com",
            &local(false),
            None,
            &Hints {
                state_dir: Some(Path::new("/Users/someone/fleet state")),
                loopback_only: false,
            },
        );
        assert!(again.contains("This Mac joins it as “Test Mac”.\n"));
        assert!(!again.contains("join#"));
        assert!(!again.contains("this-mac.token"));
        assert!(again.contains(
            "More invites: tether hub invite add <name> --state-dir \"/Users/someone/fleet state\"\n"
        ));
        assert!(again.contains(
            "Other Macs: tether hub host add <name> --state-dir \"/Users/someone/fleet state\", then on that Mac:\n  tether serve --hub https://fleet.example.com --hub-token-file <file>\n"
        ));
    }
}
