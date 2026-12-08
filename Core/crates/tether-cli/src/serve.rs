//! Starts the standalone daemon and its Unix MCP socket.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use tether_core::tools::catalog::{AllowList, Tool, parse_allow};
use tether_mcp::{DAEMON_NAME, SOCKET_ENVIRONMENT_KEY};

use crate::app::{Machine, already_running};
use crate::session::{Failure, Options, exit};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    pub allow: Option<String>,
    pub device_set: Option<String>,
    pub state_dir: Option<String>,
    pub android_only: bool,
    pub boot_avds: Vec<String>,
    pub demo: bool,
    pub detached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub notes: Vec<String>,
}

/// Locates `tether-daemon`: `TETHER_DAEMON`, sibling next to `executable`, `PATH`, or a local
/// checkout's `build/standalone/bin` / `Packages/TetherDaemon/.build/{release,debug}`.
pub fn find_daemon(
    executable: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    if let Some(found) = tether_mcp::standalone_daemon(executable, &environment) {
        return Some(found);
    }
    let cwd = std::env::current_dir().ok();
    cwd.iter()
        .map(PathBuf::as_path)
        .chain(executable.parent())
        .flat_map(Path::ancestors)
        .flat_map(|root| {
            [
                root.join("build/standalone/bin").join(DAEMON_NAME),
                root.join("Packages/TetherDaemon/.build/release")
                    .join(DAEMON_NAME),
                root.join("Packages/TetherDaemon/.build/debug")
                    .join(DAEMON_NAME),
            ]
        })
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

pub fn plan(
    request: &Request,
    json: bool,
    machine: &Machine,
    daemon: Option<PathBuf>,
) -> Result<Planned, Failure> {
    if let Some(state) = (machine.state)() {
        return Err(Failure::new(
            exit::ALREADY_RUNNING,
            already_running(state.pid),
        ));
    }
    let allowed = match &request.allow {
        Some(text) => parse_allow(text).map_err(|message| Failure::new(exit::USAGE, message))?,
        None => AllowList::default(),
    };
    let Some(program) = daemon else {
        return Err(Failure::new(
            exit::FAILED,
            "could not find tether-daemon; run `make standalone` (or `Scripts/build-standalone.sh`) or set TETHER_DAEMON.",
        ));
    };
    let mut arguments = vec![
        "--socket".into(),
        machine.socket.to_string_lossy().into_owned(),
    ];
    if let Some(path) = &request.device_set {
        arguments.extend(["--device-set".into(), path.clone()]);
    }
    if let Some(path) = &request.state_dir {
        arguments.extend(["--state-dir".into(), path.clone()]);
    }
    if !allowed.tools.is_empty() {
        arguments.extend(["--allow".into(), allowed.names()]);
    }
    if request.demo {
        arguments.push("--demo".into());
    }
    if request.android_only {
        arguments.push("--android-only".into());
    }
    for avd in &request.boot_avds {
        arguments.extend(["--boot-avd".into(), avd.clone()]);
    }
    if request.detached {
        arguments.push("--detached".into());
    }
    if json {
        arguments.push("--json".into());
    }
    let notes = allow_notes(&allowed);
    Ok(Planned {
        program,
        arguments,
        notes,
    })
}

fn allow_notes(allowed: &AllowList) -> Vec<String> {
    let mut notes: Vec<String> = allowed
        .still_ask
        .iter()
        .map(|tool| {
            let why = if *tool == Tool::UnpairDevice {
                "cannot be undone from this Mac"
            } else {
                "erases data"
            };
            format!(
                "{} {why}, so Tether still asks before it runs.",
                tool.name()
            )
        })
        .collect();
    if !allowed.left_out.is_empty() {
        let left_out: Vec<String> = allowed
            .left_out
            .iter()
            .map(|tool| {
                if tool.action_key(true) == tool.name() {
                    tool.name().to_owned()
                } else {
                    format!("{} with source", tool.name())
                }
            })
            .collect();
        notes.push(format!(
            "--allow all leaves out {}: asked every time unless you name the tool in --allow.",
            spoken_list(&left_out)
        ));
    }
    notes
}

fn spoken_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

pub fn run(request: &Request, options: &Options, json_output: bool) -> i32 {
    let machine = Machine::live(options);
    let daemon = find_daemon(&machine.executable, |key| std::env::var(key).ok());
    let planned = match plan(request, json_output, &machine, daemon) {
        Ok(planned) => planned,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            return failure.code;
        }
    };
    for note in &planned.notes {
        eprintln!("tether: {note}");
    }
    let error = std::process::Command::new(&planned.program)
        .args(&planned.arguments)
        .env(SOCKET_ENVIRONMENT_KEY, &machine.socket)
        .exec();
    eprintln!(
        "tether: could not start {}: {error}",
        planned.program.display()
    );
    exit::FAILED
}
