//! `tether update`: starts an update, or shows what there is to update to, and follows it until
//! it ends. The work goes on when this command is stopped.

use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tether_service::command::Prepare;
use tether_service::manager::Live;
use tether_service::ops::Context;
use tether_service::unit::Installed;
use tether_service::{Home, Identity, Kind, Platform, files};

use crate::launch::{self, GUARDIAN, Started, WORKER};
use crate::package::{Tools, in_container};
use crate::state::{Folder, State};
use crate::worker::{Ask, Failure, Limits, Machine};
use crate::{Outcome, Reason, Stage, Version, valid_id};

/// The word with which a Mac's hub link passes a hub's request on ([`launch::pass_on`]). It
/// answers with one line of JSON and does not wait for the update.
pub const BY_HUB: &str = "--asked-by-hub";

const OK: i32 = 0;
const FAILED: i32 = 1;
const USAGE: i32 = 2;
const POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Update { ask: Ask, json: bool },
    Check { json: bool },
    Guardian,
    Worker,
}

/// Reads the words after `update`.
pub fn parse(words: &[String]) -> Result<Request, String> {
    match words {
        [word] if word == GUARDIAN => return Ok(Request::Guardian),
        [word] if word == WORKER => return Ok(Request::Worker),
        _ => {}
    }
    let mut ask = Ask::default();
    let (mut check, mut json) = (false, false);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (word.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| words.next().cloned())
                .ok_or_else(|| format!("{name} needs a value."))
        };
        match name {
            "--version" => {
                let text = value()?;
                let version = Version::parse(&text)
                    .ok_or("--version takes a released version, such as 1.2.3.")?;
                ask.version = Some(version);
            }
            "--backup" => ask.backup = Some(PathBuf::from(value()?)),
            BY_HUB => {
                let id = value()?;
                if !valid_id(&id) {
                    return Err(format!("{BY_HUB} takes the id of a request."));
                }
                ask.by_hub = Some(id);
            }
            "--now" if inline.is_none() => ask.now = true,
            "--check" if inline.is_none() => check = true,
            "--json" if inline.is_none() => json = true,
            _ => return Err(format!("update takes no {word}.")),
        }
    }
    if ask.by_hub.is_some() && (ask.version.is_none() || ask.backup.is_some() || check) {
        return Err(format!("{BY_HUB} goes with --version and --now only."));
    }
    if check {
        if ask != Ask::default() {
            return Err("--check changes nothing and goes with --json only.".into());
        }
        return Ok(Request::Check { json });
    }
    Ok(Request::Update { ask, json })
}

pub fn usage() -> &'static str {
    "Usage:
  tether update [--version <x.y.z>] [--now] [--backup <folder>] [--json]
  tether update --check [--json]

Updates a Tether that Homebrew or npm installed and that runs as a service (tether service), and
restarts its services with the new version. Agents get no device of this Mac meanwhile, and the
update waits up to an hour for them to finish with theirs. When the new version does not answer
within two minutes, the services go back to the present one. The work goes on when this command
is stopped or the terminal closes; run it again to go on with an update that a restart of the Mac
interrupted.

Options:
  --version <x.y.z>   The version to install (default: the newest one). Never an older one.
                      Homebrew offers only its newest.
  --now               Do not wait for agents. The restart ends their holds, and what they were
                      doing with the device fails. Browsers connect again either way.
  --backup <folder>   Where to put a copy of the hub's state folder before a newer hub starts.
                      Needed when the hub runs from this installation.
  --check             Say which version is installed, which is the newest and how the last update
                      ended. Changes nothing.
  --json              Print the result as JSON.

Example:
  tether update --check
  tether update --version 0.7.1
"
}

/// Runs the command on this machine and returns its exit status. `prepare` checks a service's
/// options and says how it shows that it is up, as for `tether service`.
pub fn run(words: &[String], identity: Option<Identity>, prepare: &Prepare) -> i32 {
    run_command(words, identity, prepare, false)
}

/// The same updater on Linux, where only the workers service is installed.
pub fn run_fleet(words: &[String], identity: Option<Identity>, prepare: &Prepare) -> i32 {
    run_command(words, identity, prepare, true)
}

fn run_command(
    words: &[String],
    identity: Option<Identity>,
    prepare: &Prepare,
    fleet: bool,
) -> i32 {
    let command = if fleet { "tether-fleet" } else { "tether" };
    let help = if fleet {
        "Usage:
  tether-fleet update [--version <x.y.z>] [--now] [--json]
  tether-fleet update --check [--json]

Updates the workers service running from ~/.local/bin/tether-fleet. Download the requested
Linux release or the latest one, verify it, let agents finish and restart the service. If the
workers do not reconnect, they go back to the previous version. --now ends active holds.
--check shows the installed version, the latest release and the last update.
"
    } else {
        usage()
    };
    if words.iter().any(|word| word == "--help" || word == "-h") {
        print!("{help}");
        return OK;
    }
    let request = match parse(words) {
        Ok(Request::Update { ask, .. }) if fleet && ask.backup.is_some() => {
            eprintln!("Only an update of the hub takes --backup.");
            return USAGE;
        }
        Ok(request) => request,
        Err(message) => {
            eprintln!("{command}: {message}\n\n{help}");
            return USAGE;
        }
    };
    if fleet && !cfg!(target_os = "linux") {
        eprintln!("Use tether update on a Mac.");
        return USAGE;
    }
    let variable = |name: &str| std::env::var(name).ok();
    if let Err(message) = tether_service::refuse_root(variable, &format!("{command} update")) {
        eprintln!("{message}");
        return FAILED;
    }
    let (Some(home), Ok(program)) = (Home::from_environment(variable), std::env::current_exe())
    else {
        eprintln!("HOME is not set to an absolute folder, or this program cannot be found.");
        return FAILED;
    };
    let identity = identity.unwrap_or_else(|| Identity::from_environment(variable));
    let platform = Platform::current();
    let folder = Folder::of(&home, &identity, platform);
    let context = Context {
        platform,
        home,
        identity,
        system: &Live,
        user: tether_service::user_name(variable),
        command: format!("{command} service"),
    };
    let sign = |kind: Kind, installed: &Installed| {
        tether_service::command::sign(&context, kind, installed, prepare)
    };
    let machine = Machine {
        context: &context,
        folder: &folder,
        variable: &variable,
        sign: &sign,
        in_container: in_container(),
        limits: Limits::default(),
    };
    let given = || {
        std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map(File::from)
    };
    let done = |done: bool| if done { OK } else { FAILED };
    let mut out = std::io::stdout();
    match request {
        Request::Guardian => {
            done(given().is_ok_and(|lock| launch::run_guardian(&machine, &program, lock)))
        }
        Request::Worker => done(given().is_ok_and(|lock| launch::run_worker(&machine, lock))),
        Request::Check { json } => check(&machine, &program, json, &mut out),
        Request::Update { ask, json } => update(
            &machine,
            &program,
            ask,
            json,
            &launch::spawn_guardian,
            &mut out,
        ),
    }
}

/// Starts what `ask` wants and, unless a hub asked, follows it to its end.
pub fn update(
    machine: &Machine,
    program: &Path,
    mut ask: Ask,
    json_output: bool,
    spawn: &dyn Fn(&Path, &File) -> std::io::Result<()>,
    out: &mut dyn Write,
) -> i32 {
    if let Some(backup) = &ask.backup {
        match checked_backup(backup, &machine.context.home.home) {
            Ok(folder) => ask.backup = Some(folder),
            Err(message) => {
                eprintln!("{message}");
                return FAILED;
            }
        }
    }
    let by_hub = ask.by_hub.is_some();
    let started = match launch::start(machine, program, &ask, spawn) {
        Ok(started) => started,
        Err((reason, detail)) => {
            let answer = json!({"refused": reason});
            if by_hub {
                // The detail holds this machine's words, which stay here.
                let _ = writeln!(out, "{answer}");
                return OK;
            }
            if json_output {
                let refused = json!({"refused": reason, "message": reason.sentence()});
                let _ = writeln!(out, "{refused:#}");
                detail.iter().for_each(|detail| eprintln!("{detail}"));
            } else {
                eprintln!("{}", refused(machine, program, reason, detail));
            }
            return FAILED;
        }
    };
    if by_hub {
        // An interrupted update has to end before the one the hub wants.
        let answer = match &started {
            Started::New(id) => json!({"started": id}),
            Started::Resumed(_) => json!({"refused": Reason::Busy}),
        };
        let _ = writeln!(out, "{answer}");
        return OK;
    }
    if let Started::Resumed(_) = started {
        eprintln!("Going on with the update that was interrupted before.");
    }
    eprintln!("The update goes on by itself when this command is stopped.");
    let command = machine.context.command.trim_end_matches(" service");
    let Some(state) = follow(machine, started.id()) else {
        eprintln!("The updater stopped before it was done. Run {command} update to go on with it.");
        return FAILED;
    };
    let written = if json_output {
        writeln!(out, "{:#}", as_json(&state))
    } else {
        writeln!(out, "{}", ended(&state, &machine.context.home))
    };
    let _ = written;
    if let Started::Resumed(_) = started {
        eprintln!("Run {command} update again for another version.");
    }
    if state.progress.outcome == Some(Outcome::Failed) {
        FAILED
    } else {
        OK
    }
}

fn checked_backup(folder: &Path, home: &Path) -> Result<PathBuf, String> {
    let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let folder = files::absolute(files::text(folder)?, home, &current);
    if folder.is_dir() {
        Ok(folder)
    } else {
        Err(format!(
            "There is no folder {}. Name one that exists for the hub's backup, best on another disk.",
            folder.display()
        ))
    }
}

/// Prints each stage until the update ended. None when nobody works on it any more.
fn follow(machine: &Machine, id: &str) -> Option<State> {
    let mut told = None;
    let mut idle = 0;
    loop {
        let state = machine.folder.state().ok().flatten()?;
        if state.progress.id != id || state.finished() {
            return Some(state);
        }
        if told != Some(state.progress.stage) {
            told = Some(state.progress.stage);
            let stage = state.progress.stage;
            let spoken = match stage {
                Stage::Waiting if state.now => "stopping the workers",
                Stage::Checking if state.package.method == crate::package::Method::Linux => {
                    "checking the Linux release"
                }
                _ => stage.spoken(),
            };
            eprintln!("{}: {spoken}", stage.word());
        }
        // The lock is free for a moment while nothing runs yet, and for good after a crash.
        idle = if machine.folder.is_locked() {
            0
        } else {
            idle + 1
        };
        if idle > 8 {
            return None;
        }
        machine.context.system.sleep(POLL);
    }
}

fn as_json(state: &State) -> Value {
    let mut value = serde_json::to_value(&state.progress).unwrap_or_default();
    if let Some(reason) = state.progress.reason {
        value["message"] = json!(reason.sentence());
    }
    for (key, path) in [("previous", &state.copy), ("backup", &state.backed_up)] {
        if let Some(path) = path {
            value[key] = json!(path);
        }
    }
    if let Some(detail) = &state.detail {
        value["detail"] = json!(detail);
    }
    value
}

fn refused(machine: &Machine, program: &Path, reason: Reason, detail: Option<String>) -> String {
    let mut text = reason.sentence().to_owned();
    if let Some(detail) = detail {
        text += &format!("\n{detail}");
    }
    let by_hand = machine
        .package(program)
        .ok()
        .map(|package| package.by_hand(None));
    if let (Reason::NoService, Some(by_hand)) = (reason, by_hand) {
        text += &format!("\nRun: {by_hand}");
    }
    text
}

/// How an update ended, for the person at the machine.
pub fn ended(state: &State, home: &Home) -> String {
    let progress = &state.progress;
    let from = progress.from;
    let to = progress
        .to
        .map_or_else(|| "a newer version".to_owned(), |to| to.to_string());
    let shown = |path: &Path| files::shown(path, &home.home);
    let mut text = match progress.outcome {
        Some(Outcome::Updated) => format!("Updated from {from} to {to}."),
        Some(Outcome::Current) => format!("{from} is installed and runs already."),
        _ => {
            let stage = progress.failed_at.unwrap_or(progress.stage);
            let reason = progress.reason.unwrap_or(Reason::Unknown);
            let mut text = format!("The update to {to} failed ({}). {reason}", stage.word());
            if let Some(detail) = &state.detail {
                text += &format!("\n{detail}");
            }
            text += "\n";
            text += &standing(state);
            text
        }
    };
    if let Some(backup) = &state.backed_up {
        text += &format!("\nThe hub's state from before is in {}.", shown(backup));
    }
    if progress.outcome == Some(Outcome::Updated)
        && let Some(copy) = &state.copy
    {
        text += &format!("\nVersion {from} is kept in {}.", shown(copy));
    }
    text
}

/// What runs after a failed update, and what is left to do by hand.
fn standing(state: &State) -> String {
    let from = state.progress.from;
    let command = state.package.updater();
    if state.progress.down {
        let mut text = format!(
            "Version {from} could not be started again either. See {command} service status and \
             {command} service logs, then {command} service start for each service that is stopped."
        );
        if let Some(backup) = &state.backed_up
            && state.has(Kind::Hub)
        {
            text += &format!(
                "\nWhen the hub says that its database is from a newer version, move its state \
                 folder aside, copy {} to its place with ditto, and start it.",
                backup.display()
            );
        }
        return text;
    }
    let installed = matches!(
        state.progress.failed_at,
        Some(Stage::Installing | Stage::Restarting | Stage::Returning)
    );
    if !installed {
        return format!("Nothing was installed; {from} runs.");
    }
    format!(
        "The services run {from}. If the installation on disk was replaced, they run the copy \
         Tether kept, and the next {command} update takes them back to the installed program. By \
         hand: {}, then {command} update.",
        state.package.by_hand(None)
    )
}

/// `--check`.
fn check(machine: &Machine, program: &Path, json_output: bool, out: &mut dyn Write) -> i32 {
    let last = machine.folder.progress();
    let found = machine.package(program).map_err(|reason| (reason, None));
    let looked = found.and_then(|package| {
        machine
            .folder
            .open()
            .map_err(|why| (Reason::StateUnusable, Some(why)))?;
        let lock = machine
            .folder
            .installer_lock(Duration::ZERO, &|_| {})
            .map_err(|why| (Reason::StateUnusable, Some(why)))?
            .ok_or((Reason::Busy, None))?;
        let mut tools = Tools {
            folder: machine.folder,
            variable: machine.variable,
            lock: &lock,
            output: machine.folder.fresh_output(),
        };
        let newest = package
            .newest(&mut tools)
            .map_err(|reason| (reason, None))?;
        let _ = machine.folder.write_newest(newest);
        Ok::<_, Failure>((package, newest))
    });
    let installed = machine.version_at(program);
    let mut value = json!({
        "installed": installed,
        "last": last,
    });
    let code = match &looked {
        Ok((package, newest)) => {
            value["method"] = json!(package.method);
            value["newest"] = json!(newest);
            value["services"] = machine
                .services(package)
                .iter()
                .map(|(entry, _)| {
                    json!({
                        "kind": entry.service.kind.word(),
                        "state": entry.state.word(),
                        "running_version": entry.running_version,
                    })
                })
                .collect();
            OK
        }
        Err((reason, _)) => {
            value["reason"] = json!(reason);
            value["message"] = json!(reason.sentence());
            FAILED
        }
    };
    let text = if json_output {
        format!("{value:#}")
    } else {
        let installed = installed.map_or_else(|| "unknown".to_owned(), |v| v.to_string());
        let mut text = match &looked {
            Ok((package, newest)) => format!(
                "Installed: {installed}, with {}\nNewest:    {newest}",
                package.manager_name()
            ),
            Err((reason, _)) => format!("Installed: {installed}\n{reason}"),
        };
        if let Some(services) = value["services"].as_array() {
            if services.is_empty() {
                text += "\nNo service runs from this installation.";
            }
            for service in services {
                text += &format!(
                    "\n{}: {}, version {}",
                    service["kind"].as_str().unwrap_or_default(),
                    service["state"].as_str().unwrap_or_default(),
                    service["running_version"].as_str().unwrap_or("unknown")
                );
            }
        }
        if let Some(last) = &last {
            let to = last
                .to
                .map_or_else(|| "a newer version".to_owned(), |to| to.to_string());
            text += &match (last.outcome, last.reason) {
                (None, _) => format!("\nAn update to {to} runs now: {}.", last.stage.spoken()),
                (Some(Outcome::Failed), reason) => format!(
                    "\nThe last update, to {to}, failed ({}). {}",
                    last.failed_at.unwrap_or(last.stage).word(),
                    reason.unwrap_or(Reason::Unknown)
                ),
                (Some(_), _) => format!("\nThe last update, to {to}, went through."),
            };
        }
        text
    };
    let _ = writeln!(out, "{text}");
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn the_words_name_a_version_and_nothing_else_for_a_package_manager() {
        let Ok(Request::Update { ask, json }) = parse(&words(
            "--version 0.8.0 --now --backup /Volumes/Backup --json",
        )) else {
            panic!("not an update");
        };
        assert_eq!(ask.version, Version::parse("0.8.0"));
        assert!(ask.now && json);
        assert_eq!(ask.backup.as_deref(), Some(Path::new("/Volumes/Backup")));
        assert_eq!(parse(&words("--check")), Ok(Request::Check { json: false }));
        assert_eq!(parse(&words("--guardian")), Ok(Request::Guardian));
        for text in [
            "--version latest",
            "--version",
            "--version=0.8.0-beta",
            "--version 0.8.0 --registry=https://example.com",
            "0.8.0",
            "--check --now",
            "--check --version 0.8.0",
            "--now=yes",
            "--guardian --now",
            "--asked-by-hub ../a --version 0.8.0",
            "--asked-by-hub a",
            "--asked-by-hub a --version 0.8.0 --backup /tmp",
        ] {
            assert!(parse(&words(text)).is_err(), "{text}");
        }
    }
}
