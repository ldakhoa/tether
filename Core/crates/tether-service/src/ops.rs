//! What `tether service` does: install, status, start, stop, restart, logs, print and remove.
//! The programs check their own options and say how to tell that they are up; everything else
//! happens here, the same for every kind and both platforms.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use crate::environment::Environment;
use crate::files::{self, shown};
use crate::manager::{Loaded, Manager, System};
use crate::unit::{self, Installed, Ownership, Unit};
use crate::wsl::{TO_WSL_2, TURN_ON_SYSTEMD, Wsl};
use crate::{Home, Identity, Kind, Platform, Service, log};

/// How long `install` and `start` wait for the program's own answer.
pub const READY_WITHIN: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(250);
/// How often `stop` says it is still waiting.
const PROGRESS_EVERY: Duration = Duration::from_secs(10);
/// The option the programs take to write their own bounded log.
pub const LOG_FILE_OPTION: &str = "--log-file";
const UNIT_LIMIT: u64 = 256 * 1024;

/// The machine and the user a command works for.
pub struct Context<'a> {
    pub platform: Platform,
    pub home: Home,
    pub identity: Identity,
    pub system: &'a dyn System,
    /// The user's login name, for the commands the person may run.
    pub user: String,
    /// The words the person runs this with (`tether service`, `tether hub service`,
    /// `tether-hub service`), for the commands the messages name.
    pub command: String,
}

impl Context<'_> {
    pub fn manager(&self) -> Manager<'_> {
        Manager {
            platform: self.platform,
            system: self.system,
        }
    }

    /// The label or unit name the manager knows the service by.
    pub fn id(&self, service: &Service) -> String {
        match self.platform {
            Platform::Launchd => service.label(&self.identity),
            Platform::Systemd => service.unit_name(&self.identity),
        }
    }

    pub fn unit_path(&self, service: &Service) -> PathBuf {
        self.home.unit_path(self.platform, &self.identity, service)
    }

    fn shown(&self, path: &Path) -> String {
        shown(path, &self.home.home)
    }

    /// The services of `kind` this build has installed, by their unit files.
    pub fn installed(&self, kind: Kind) -> Vec<Service> {
        let mut found: Vec<Service> = std::fs::read_dir(self.home.unit_folder(self.platform))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                Service::from_file_name(
                    &entry.file_name().to_string_lossy(),
                    self.platform,
                    &self.identity,
                )
            })
            .filter(|service| service.kind == kind)
            .collect();
        found.sort_by(|a, b| a.suffix.cmp(&b.suffix));
        found
    }

    /// The one installed service of `kind`, or the one `suffix` names. `Ok(None)` when none is.
    pub fn find(
        &self,
        kind: Kind,
        suffix: Option<Option<String>>,
    ) -> Result<Option<Service>, String> {
        if let Some(suffix) = suffix {
            let service = Service::new(kind, suffix);
            return Ok(self.unit_path(&service).exists().then_some(service));
        }
        let mut installed = self.installed(kind);
        match installed.len() {
            0 => Ok(None),
            1 => Ok(installed.pop()),
            _ => Err(format!(
                "{} {} services are installed, for different state folders. Name one with --state-dir.",
                installed.len(),
                kind.word()
            )),
        }
    }
}

/// What to install.
pub struct Install<'a> {
    pub service: Service,
    /// The program's stable path (`/opt/homebrew/bin/tether`, not the folder it points into).
    pub program: PathBuf,
    /// Its arguments, with every path absolute.
    pub arguments: Vec<String>,
    pub environment: Environment,
    /// What runs, for people: "the hub on http://127.0.0.1:48640".
    pub what: String,
    /// Says whether the program answers yet; the reason when it does not.
    pub ready: &'a mut dyn FnMut() -> Result<(), String>,
    /// A line the program prints once it runs, the sign of life when it answers nowhere (a Mac
    /// for agents only opens no socket). With one, `ready` is not asked.
    pub started_by: Option<&'static str>,
    /// Asked after the previous service stopped and before the unit loads: what already
    /// answers where the service will (a hub started in a terminal), as a sentence that says
    /// what to do. Anything that answers then is not this service.
    pub occupied: &'a mut dyn FnMut() -> Option<String>,
    /// Replace an edited unit, keeping it beside the new one.
    pub force: bool,
    /// What only the person can do, beyond what every service of the platform needs.
    pub notes: Vec<String>,
    /// What the service has to reach after it answers, read from what it prints.
    pub goal: Option<Goal>,
}

/// Something a service reaches after it answers, which only what it prints tells: a Mac's
/// socket answers before the hub has taken it, or refused its token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goal {
    /// What it reached, for the report: "joined to https://fleet.example.com".
    pub reached: String,
    /// What it is waiting for, for the report: "not joined to https://fleet.example.com yet".
    pub pending: String,
    /// A line that says it reached the goal.
    pub reached_by: &'static str,
    /// Lines that say it was refused, and will not reach the goal by waiting.
    pub refused_by: &'static [&'static str],
    /// A line that says it lost the goal after it had reached it, and tries again.
    pub lost_by: &'static str,
    /// How long to wait for either after the service answers.
    pub within: Duration,
}

/// How `start` and `restart` tell that the service came up: what `install` waits for, built
/// from the arguments in the installed unit.
pub struct Sign<'a> {
    pub ready: Box<dyn FnMut() -> Result<(), String> + 'a>,
    pub started_by: Option<&'static str>,
    pub goal: Option<Goal>,
    /// As for [`Install::occupied`], asked once the service is out and before it starts.
    pub occupied: Box<dyn FnMut() -> Option<String> + 'a>,
}

/// How many polls a process must keep running when nothing better tells it is up.
pub const STEADY_POLLS: u32 = 8;

impl Sign<'_> {
    /// When nothing better is known: the process keeps running for two seconds.
    pub fn steady() -> Self {
        let mut polls = 0;
        Self {
            ready: Box::new(move || {
                polls += 1;
                if polls >= STEADY_POLLS {
                    Ok(())
                } else {
                    Err("it has not kept running for two seconds yet".to_owned())
                }
            }),
            started_by: None,
            goal: None,
            occupied: Box::new(|| None),
        }
    }
}

/// How a [`Goal`] stands when `install` stops waiting.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Reached {
    Yes,
    /// The process that came up ended while it waited.
    Ended,
    /// Refused, with the line that says so.
    Refused(String),
    /// Neither yet, with the last line the service printed.
    NotYet(Option<String>),
}

/// The line without the time `--log-file` puts in front of it.
fn without_time(line: &str) -> &str {
    let width = log::timestamp(SystemTime::UNIX_EPOCH).len();
    match line.get(..width) {
        Some(time) if time.ends_with('Z') && line.as_bytes().get(width) == Some(&b' ') => {
            &line[width + 1..]
        }
        _ => line,
    }
}

/// Reads what the service printed since `since` until it says it reached the goal or was
/// refused, or `goal.within` passes.
fn wait_goal(
    context: &Context,
    service: &Service,
    installed: Option<&Installed>,
    goal: &Goal,
    since: SystemTime,
    pid: u32,
) -> Reached {
    let manager = context.manager();
    let id = context.id(service);
    let mut waited = Duration::ZERO;
    loop {
        let lines = said(context, service, installed, since, pid);
        for line in &lines {
            let line = without_time(line);
            if line.contains(goal.reached_by) {
                return Reached::Yes;
            }
            if goal.refused_by.iter().any(|refused| line.contains(refused)) {
                return Reached::Refused(line.to_owned());
            }
        }
        if manager.query(&id).running() != Some(pid) {
            return Reached::Ended;
        }
        if waited >= goal.within {
            return Reached::NotYet(lines.last().map(|line| without_time(line).to_owned()));
        }
        context.system.sleep(POLL);
        waited += POLL;
    }
}

/// `word` as a shell would need it typed.
pub fn quoted(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=@%+,-".contains(c))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The command line a unit runs, for people.
pub fn command_line(program: &Path, arguments: &[String]) -> String {
    std::iter::once(program.to_string_lossy().into_owned())
        .chain(arguments.iter().cloned())
        .map(|word| quoted(&word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The unit `install` would write, with its path.
pub fn planned(context: &Context, install: &Install) -> Result<(PathBuf, String), String> {
    let path = context.unit_path(&install.service);
    let mut arguments = install.arguments.clone();
    files::text(&install.program)?;
    if let Some(log) = context
        .home
        .log_path(context.platform, &context.identity, &install.service)
    {
        arguments.extend([LOG_FILE_OPTION.to_owned(), files::text(&log)?.to_owned()]);
    }
    let unit = Unit {
        label: context
            .id(&install.service)
            .trim_end_matches(".service")
            .to_owned(),
        kind: install.service.kind,
        program: install.program.clone(),
        arguments,
        environment: install.environment.kept.clone(),
        working_directory: context.home.home.clone(),
    };
    Ok((path, unit::render(context.platform, &unit)?))
}

/// The edited file beside the unit: `….plist.edited`, which launchd does not load.
fn edited_copy(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".edited");
    PathBuf::from(name)
}

/// Reads the unit at `path` and checks that Tether may replace or remove it.
fn checked_own(path: &Path, force: bool, action: &str) -> Result<Option<String>, String> {
    let Some(text) = files::read_own(path, UNIT_LIMIT)? else {
        return Ok(None);
    };
    match unit::ownership(&text) {
        Ownership::Own => Ok(Some(text)),
        Ownership::Foreign => Err(format!(
            "{} was not written by Tether, so Tether does not {action} it. Move it away yourself if it should go.",
            path.display()
        )),
        Ownership::Edited if !force => Err(format!(
            "{} was edited since Tether wrote it. Run the command again with --force to {action} it; the edited file is kept beside it as {}.",
            path.display(),
            edited_copy(path).display()
        )),
        Ownership::Edited => {
            files::write_private(&edited_copy(path), &text)?;
            Ok(Some(text))
        }
    }
}

/// The last lines a service wrote since `since`, from its log or the journal: what this start
/// said, never what an earlier run left in the log.
fn last_lines(
    context: &Context,
    service: &Service,
    installed: Option<&Installed>,
    count: usize,
    since: SystemTime,
) -> Vec<String> {
    match context.platform {
        Platform::Launchd => {
            let from = log::timestamp(since);
            installed
                .and_then(|installed| installed.option(LOG_FILE_OPTION))
                .and_then(|path| log::tail(Path::new(path), 1000).ok())
                .unwrap_or_default()
                .into_iter()
                .filter(|line| {
                    line.get(..from.len())
                        .is_some_and(|time| time >= from.as_str())
                })
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .take(count)
                .rev()
                .collect()
        }
        Platform::Systemd => {
            let since = since
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let ran = context.system.run(
                crate::manager::journalctl(),
                &[
                    "--user".into(),
                    "--unit".into(),
                    context.id(service),
                    "--since".into(),
                    format!("@{since}"),
                    "--lines".into(),
                    count.to_string(),
                    "--no-pager".into(),
                    "--output".into(),
                    "cat".into(),
                ],
            );
            if ran.success {
                ran.stdout
                    .lines()
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            }
        }
    }
}

/// What the process `pid` said since `since`. The times in a log count whole seconds, so the
/// last words of the run before may bear the same one: on macOS only what follows this
/// process's own start line counts.
fn said(
    context: &Context,
    service: &Service,
    installed: Option<&Installed>,
    since: SystemTime,
    pid: u32,
) -> Vec<String> {
    const MOST: usize = 1000;
    let mut lines = last_lines(context, service, installed, MOST, since);
    if context.platform == Platform::Launchd {
        match lines.iter().rposition(|line| log::is_start(line, pid)) {
            Some(start) => lines = lines.split_off(start + 1),
            // It said so much already that its start line is out of reach.
            None if lines.len() == MOST => {}
            None => lines.clear(),
        }
    }
    lines
}

/// What to say on a Linux machine that systemd does not run, with what turns it on where that is
/// known: in a distribution inside Windows it is off unless a file says otherwise.
pub fn no_systemd(context: &Context) -> String {
    match context.system.machine().wsl {
        Some(Wsl::One) => format!(
            "This is WSL 1, which has no systemd, so no service can run. {TO_WSL_2}"
        ),
        Some(Wsl::Two) => format!(
            "systemd does not run in this WSL distribution, so no service can run: {TURN_ON_SYSTEMD}."
        ),
        None => "systemd does not run this machine, so no service can run. Start the program yourself, or from the service manager this machine has.".into(),
    }
}

/// What to say when nobody is logged in to run a service.
fn no_session(context: &Context) -> String {
    match context.platform {
        Platform::Launchd => "Nobody is logged in to this Mac's desktop, so there is no session to run the service in (an SSH login has none). Log in at the Mac, or with Screen Sharing, then run this again. Nothing was written.".into(),
        Platform::Systemd if !context.system.machine().systemd => {
            format!("{} Nothing was written.", no_systemd(context))
        }
        Platform::Systemd => format!(
            "There is no systemd user manager for this login (systemctl --user cannot connect). Log in on the machine, or have an administrator run loginctl enable-linger {}, then run this again. Nothing was written.",
            context.user
        ),
    }
}

/// Polls until the service runs and `ready` says yes, or it exits, or the time is up.
fn wait_ready(
    context: &Context,
    service: &Service,
    installed: Option<&Installed>,
    sign: (&mut dyn FnMut() -> Result<(), String>, Option<&'static str>),
    since: SystemTime,
    within: Duration,
) -> Result<u32, String> {
    let (ready, started_by) = sign;
    let manager = context.manager();
    let id = context.id(service);
    let mut waited = Duration::ZERO;
    let mut reason = String::from("it did not answer");
    loop {
        let query = manager.query(&id);
        match query.loaded {
            Loaded::Running { pid } => match started_by {
                Some(started) => {
                    if said(context, service, installed, since, pid)
                        .iter()
                        .any(|line| without_time(line).contains(started))
                    {
                        return Ok(pid);
                    }
                    reason = "it has not said that it started".into();
                }
                None => match ready() {
                    Ok(()) => return Ok(pid),
                    Err(why) => reason = why,
                },
            },
            Loaded::NoSession => {
                return Err("there is no user session to run it in".into());
            }
            Loaded::Stopped | Loaded::NotLoaded => {
                if let Some(exit) = query.last_exit {
                    return Err(format!("it stopped at once ({exit})"));
                }
            }
        }
        if waited >= within {
            return Err(format!(
                "it did not come up within {} seconds: {reason}",
                within.as_secs()
            ));
        }
        context.system.sleep(POLL);
        waited += POLL;
    }
}

/// Waits until the service runs and shows its sign of life, then for its goal. The process
/// that came up must still be the one running at the end: one that ended meanwhile did not
/// start, whatever it printed.
fn come_up(
    context: &Context,
    service: &Service,
    installed: Option<&Installed>,
    sign: (&mut dyn FnMut() -> Result<(), String>, Option<&'static str>),
    goal: Option<&Goal>,
    since: SystemTime,
    within: Duration,
) -> Result<(u32, Option<Reached>), String> {
    let pid = wait_ready(context, service, installed, sign, since, within)?;
    let reached = match goal {
        None => None,
        Some(goal) => match wait_goal(context, service, installed, goal, since, pid) {
            Reached::Refused(line) => return Err(format!("it was refused. It said: “{line}”")),
            Reached::Ended => return Err("it ended while it waited for its hub".into()),
            other => Some(other),
        },
    };
    if context.manager().query(&context.id(service)).running() != Some(pid) {
        return Err(format!("it ended right after it started (pid {pid})"));
    }
    Ok((pid, reached))
}

/// The link line of a report: whether the goal was reached.
fn link_line(
    context: &Context,
    kind: Kind,
    goal: Option<&Goal>,
    reached: Option<Reached>,
) -> String {
    match (goal, reached) {
        (Some(goal), Some(Reached::Yes)) => format!("  Link:  {}\n", goal.reached),
        (Some(goal), Some(Reached::NotYet(last))) => {
            let mut text = format!("  Link:  {}", goal.pending);
            if let Some(last) = last {
                text += &format!("; its last line: “{last}”");
            }
            text += &format!(
                ". It keeps trying; follow it with {} logs {} --follow.\n",
                context.command,
                kind.word()
            );
            text
        }
        _ => String::new(),
    }
}

/// Loads the unit from before an update again, if the service was on; one the person had
/// stopped stays stopped. Says which, for the message.
fn load_again(context: &Context, id: &str, path: &Path, was_on: bool) -> String {
    let manager = context.manager();
    if !was_on {
        manager.reload();
        "The service as it was before is in place, stopped as it was.".into()
    } else if manager.load(id, path).is_ok() {
        "The service as it was before is in place and started again.".into()
    } else {
        format!(
            "The service as it was before is in place, but did not start; see {} status.",
            context.command
        )
    }
}

/// Installs the service, or updates and restarts the one installed. Never leaves a unit that
/// did not come up: it removes it again, and puts back the previous one of an update.
pub fn install(context: &Context, install: Install, out: &mut dyn Write) -> Result<(), String> {
    let service = install.service.clone();
    let manager = context.manager();
    let id = context.id(&service);
    // Ask the manager first: with nobody logged in, write nothing.
    let before = manager.query(&id);
    if before.loaded == Loaded::NoSession {
        return Err(no_session(context));
    }
    let (path, text) = planned(context, &install)?;
    let previous = checked_own(&path, install.force, "replace")?;
    let log_path = context
        .home
        .log_path(context.platform, &context.identity, &service);
    // Whether the service was on: `stop` takes a launchd service out, and leaves a systemd one
    // loaded with nothing wrong.
    let was_on = previous.is_some()
        && match context.platform {
            Platform::Launchd => before.loaded != Loaded::NotLoaded,
            Platform::Systemd => before.running().is_some() || before.last_exit.is_some(),
        };
    let folders = || {
        files::private_folder(path.parent().expect("a unit path has a folder"))?;
        match &log_path {
            Some(log) => files::private_folder(log.parent().expect("a log path has a folder")),
            None => Ok(()),
        }
    };
    if previous.is_some() {
        // A folder that cannot be used is found while the service still runs.
        folders()?;
    }
    // The service from before stops, with its cleanup, before the new unit loads: launchd
    // will not load a label that is still stopping.
    if before.loaded != Loaded::NotLoaded {
        // The service that runs now stops as its own unit says: a hub that joined this Mac
        // has the Mac's cleanup to finish.
        let running = previous
            .as_deref()
            .and_then(|text| unit::parse(context.platform, text))
            .map_or_else(
                || install.arguments.clone(),
                |installed| installed.arguments,
            );
        let limit = service.kind.stop_timeout_for(&running);
        stop_and_wait(context, &service, limit, out)?;
    }
    // With the previous service stopped, whatever answers where the new one will is someone
    // else's: it would answer for the new service while that fails to bind.
    if let Some(taken) = (install.occupied)() {
        let mut message = format!("{} cannot start: {taken}", capitalized(&install.what));
        message.push('\n');
        if previous.is_some() {
            message.push_str(&load_again(context, &id, &path, was_on));
        } else {
            message.push_str("Nothing was installed.");
        }
        return Err(message);
    }
    // An unchanged unit is loaded again all the same, so the program on disk now runs.
    if let Err(error) = folders().and_then(|()| files::write_private(&path, &text)) {
        return Err(if previous.is_some() {
            format!("{error}\n{}", load_again(context, &id, &path, was_on))
        } else {
            format!("{error}\nNothing was installed.")
        });
    }
    let attempt = SystemTime::now();
    let installed = unit::parse(context.platform, &text);
    // Answering is not all: a Mac also has to be taken by its hub.
    let started = manager.load(&id, &path).and_then(|()| {
        come_up(
            context,
            &service,
            installed.as_ref(),
            (install.ready, install.started_by),
            install.goal.as_ref(),
            attempt,
            READY_WITHIN,
        )
    });
    let (pid, reached) = match started {
        Ok(started) => started,
        Err(reason) => {
            let lines = last_lines(context, &service, installed.as_ref(), 5, attempt);
            let mut message = format!("{} did not start: {reason}.", capitalized(&install.what));
            if !lines.is_empty() {
                message.push_str("\nIts last lines:\n");
                for line in &lines {
                    message.push_str("  ");
                    message.push_str(line);
                    message.push('\n');
                }
            }
            // Wait for this instance to be gone before the old unit goes back or the new one
            // goes away.
            let limit = service.kind.stop_timeout_for(&install.arguments);
            if let Err(stopping) = stop_and_wait(context, &service, limit, out) {
                message.push_str(&format!(
                    "\n{stopping} The unit stays at {} until it stops; run {} remove {} then.",
                    path.display(),
                    context.command,
                    service.kind.word()
                ));
                return Err(message);
            }
            match previous {
                Some(previous) => {
                    message.push('\n');
                    match files::write_private(&path, &previous) {
                        Ok(()) => message.push_str(&load_again(context, &id, &path, was_on)),
                        Err(error) => message.push_str(&format!(
                            "The unit from before could not be put back: {error}"
                        )),
                    }
                }
                None => {
                    manager.disable(&id);
                    match files::remove(&path) {
                        Ok(_) => message.push_str("\nNothing was installed."),
                        Err(error) => {
                            message.push_str(&format!("\nIts unit could not be removed: {error}"))
                        }
                    }
                    manager.forget(&id);
                }
            }
            return Err(message.trim_end().to_owned());
        }
    };
    let verb = if previous.is_some() {
        "Updated and restarted"
    } else {
        "Installed"
    };
    let mut text = format!(
        "{verb} {} as a service (pid {pid}).\n  Runs:  {}\n  Unit:  {}\n",
        install.what,
        command_line(&install.program, &install.arguments),
        context.shown(&path),
    );
    text += &link_line(context, service.kind, install.goal.as_ref(), reached);
    match &log_path {
        Some(log) => {
            text += &format!(
                "  Log:   {} ({} logs {})\n",
                context.shown(log),
                context.command,
                service.kind.word()
            )
        }
        None => {
            text += &format!(
                "  Log:   the journal ({} logs {})\n",
                context.command,
                service.kind.word()
            )
        }
    }
    if !install.environment.left_out.is_empty() {
        text += &format!(
            "  Left out of its environment: {}. A service keeps only settings that hold no secret.\n",
            install.environment.left_out.join(", ")
        );
    }
    if install.environment.dropped_path_entries > 0 {
        text += "  PATH keeps only absolute folders; relative entries were left out.\n";
    }
    let mut todo = platform_notes(context);
    todo.extend(install.notes);
    if !todo.is_empty() {
        text += "\nStill yours to do:\n";
        for note in todo {
            text += &format!("  - {note}\n");
        }
    }
    out.write_all(text.as_bytes())
        .map_err(|error| error.to_string())
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// What only the person can turn on for a service to run without them.
pub fn platform_notes(context: &Context) -> Vec<String> {
    match context.platform {
        Platform::Launchd => vec![
            "It runs while you are logged in and starts again at your next login. After the Mac restarts, nothing runs until this account logs in: turn on automatic login in System Settings ▸ Users & Groups. With FileVault on, macOS does not log in automatically, so someone has to unlock the Mac after each restart.".into(),
        ],
        Platform::Systemd => {
            let mut notes = Vec::new();
            if context.manager().lingers(&context.user) != Some(true) {
                notes.push(format!(
                    "It runs while you are logged in. To keep it running after you log out and start it at boot, an administrator runs: loginctl enable-linger {}",
                    context.user
                ));
            }
            if context.system.machine().wsl.is_some() {
                notes.push("Windows ends a distribution that no Windows program uses, with every service in it, and starts none by itself. A scheduled task in Windows keeps this one running: see \"A Windows PC\" in docs/fleet-disposable-workers.md.".into());
            }
            notes
        }
    }
}

/// Where a service stands, for `status` and `doctor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    Running,
    Stopped,
    Broken(String),
    /// Nobody logged in, or no user bus: the manager cannot be asked.
    NotLoaded,
}

impl State {
    pub fn word(&self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Broken(_) => "broken",
            Self::NotLoaded => "not_loaded",
        }
    }
}

/// One line of `status`.
#[derive(Clone, Debug)]
pub struct Entry {
    pub service: Service,
    pub state: State,
    pub unit: Option<PathBuf>,
    pub installed: Option<Installed>,
    pub edited: bool,
    pub pid: Option<u32>,
    pub since: Option<SystemTime>,
    pub running_version: Option<String>,
    pub installed_version: Option<String>,
    pub restart_due: bool,
    pub last_exit: Option<String>,
    pub runs: u32,
    /// Three or more starts that each ended with a failure.
    pub crashing: bool,
    pub last_line: Option<String>,
}

impl Entry {
    fn empty(service: Service, state: State) -> Self {
        Self {
            service,
            state,
            unit: None,
            installed: None,
            edited: false,
            pid: None,
            since: None,
            running_version: None,
            installed_version: None,
            restart_due: false,
            last_exit: None,
            runs: 0,
            crashing: false,
            last_line: None,
        }
    }

    /// The log file, when the service writes one.
    pub fn log(&self) -> Option<PathBuf> {
        self.installed
            .as_ref()
            .and_then(|installed| installed.option(LOG_FILE_OPTION))
            .map(PathBuf::from)
    }
}

fn version_of(context: &Context, program: &Path) -> Option<String> {
    let ran = context
        .system
        .run(&program.to_string_lossy(), &["--version".to_owned()]);
    ran.success
        .then(|| {
            ran.stdout
                .lines()
                .next()?
                .split_whitespace()
                .last()
                .map(str::to_owned)
        })
        .flatten()
}

/// When the program at `path` last changed. A package may keep the time its files were built, so
/// the time they were put here counts too, and that of the link that leads to them.
fn changed(path: &Path) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let put = |metadata: &std::fs::Metadata| {
        let seconds = u64::try_from(metadata.ctime()).ok()?;
        SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
    };
    let target = std::fs::metadata(path).ok()?;
    let link = std::fs::symlink_metadata(path).ok()?;
    [target.modified().ok(), put(&target), put(&link)]
        .into_iter()
        .flatten()
        .max()
}

/// What the manager and the files say about one installed service.
pub fn entry(context: &Context, service: &Service) -> Entry {
    let path = context.unit_path(service);
    let mut entry = Entry::empty(service.clone(), State::NotInstalled);
    let text = match files::read_own(&path, UNIT_LIMIT) {
        Ok(None) => return entry,
        Ok(Some(text)) => text,
        Err(reason) => {
            entry.unit = Some(path);
            entry.state = State::Broken(reason);
            return entry;
        }
    };
    entry.unit = Some(path.clone());
    match unit::ownership(&text) {
        Ownership::Foreign => {
            entry.state = State::Broken(format!(
                "{} was not written by Tether",
                context.shown(&path)
            ));
            return entry;
        }
        Ownership::Edited => entry.edited = true,
        Ownership::Own => {}
    }
    let Some(installed) = unit::parse(context.platform, &text) else {
        entry.state = State::Broken(format!("{} cannot be read", context.shown(&path)));
        return entry;
    };
    let program_exists = installed.program.is_file();
    entry.installed = Some(installed.clone());
    let query = context.manager().query(&context.id(service));
    entry.last_exit = query.last_exit.clone();
    entry.runs = query.runs;
    entry.state = match query.loaded {
        Loaded::Running { pid } => {
            entry.pid = Some(pid);
            State::Running
        }
        Loaded::Stopped | Loaded::NotLoaded => State::Stopped,
        Loaded::NoSession => State::NotLoaded,
    };
    if !program_exists {
        entry.state = State::Broken(format!(
            "its program {} is gone; install the service again from where the program is now",
            installed.program.display()
        ));
        return entry;
    }
    entry.installed_version = version_of(context, &installed.program);
    let lines = last_lines(
        context,
        service,
        Some(&installed),
        200,
        std::time::UNIX_EPOCH,
    );
    entry.last_line = lines.last().cloned();
    if let Some(pid) = entry.pid {
        let elapsed = context.manager().elapsed(pid);
        entry.since = elapsed.and_then(|elapsed| SystemTime::now().checked_sub(elapsed));
        entry.running_version =
            log::started_version(&lines, pid).or_else(|| log::version_started(&entry.log()?, pid));
        // Without the version it started with, only a program that has not changed since then
        // tells which one runs.
        let newer = match (changed(&installed.program), entry.since) {
            (Some(changed), Some(since)) => Some(changed > since),
            _ => None,
        };
        entry.restart_due = match (&entry.running_version, &entry.installed_version) {
            (Some(running), Some(now)) => running != now,
            _ => newer == Some(true),
        };
        if entry.running_version.is_none() && newer == Some(false) {
            entry.running_version = entry.installed_version.clone();
        }
    }
    let short = entry
        .since
        .and_then(|since| since.elapsed().ok())
        .is_none_or(|ran| ran < Duration::from_secs(60));
    entry.crashing = entry.runs >= 3 && entry.last_exit.is_some() && short;
    entry
}

/// One entry per kind, plus one for each further suffixed service of a kind.
pub fn entries(context: &Context, kinds: &[Kind]) -> Vec<Entry> {
    let mut entries = Vec::new();
    for kind in kinds {
        let installed = context.installed(*kind);
        if installed.is_empty() {
            entries.push(Entry::empty(Service::new(*kind, None), State::NotInstalled));
        }
        for service in installed {
            entries.push(entry(context, &service));
        }
    }
    entries
}

fn seconds(time: SystemTime) -> Option<u64> {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

pub fn entry_json(context: &Context, entry: &Entry) -> Value {
    let mut value = json!({
        "kind": entry.service.kind.word(),
        "suffix": entry.service.suffix,
        "state": entry.state.word(),
        "label": context.id(&entry.service),
    });
    if let State::Broken(reason) = &entry.state {
        value["reason"] = json!(reason);
    }
    if let Some(unit) = &entry.unit {
        value["unit"] = json!(unit);
        value["edited"] = json!(entry.edited);
    }
    if let Some(installed) = &entry.installed {
        value["program"] = json!(installed.program);
    }
    if let Some(log) = entry.log() {
        value["log"] = json!(log);
    }
    for (key, field) in [
        ("running_version", &entry.running_version),
        ("installed_version", &entry.installed_version),
        ("last_exit", &entry.last_exit),
    ] {
        if let Some(text) = field {
            value[key] = json!(text);
        }
    }
    if let Some(pid) = entry.pid {
        value["pid"] = json!(pid);
        value["since"] = json!(entry.since.and_then(seconds));
        value["restart_due"] = json!(entry.restart_due);
    }
    if entry.crashing {
        value["crashing"] = json!(true);
        value["starts"] = json!(entry.runs);
        value["last_line"] = json!(entry.last_line);
    }
    value
}

/// A line or two for people about one entry.
pub fn entry_text(context: &Context, entry: &Entry) -> String {
    let mut name = entry.service.kind.word().to_owned();
    if let Some(suffix) = &entry.service.suffix {
        name += &format!(" ({suffix})");
    }
    let mut text = match &entry.state {
        State::NotInstalled => format!("{name}: not installed"),
        State::Running => {
            let mut line = format!("{name}: running, pid {}", entry.pid.unwrap_or_default());
            if let Some(since) = entry.since {
                line += &format!(", since {}", log::timestamp(since));
            }
            if let Some(version) = &entry.running_version {
                line += &format!(", version {version}");
            }
            line
        }
        State::Stopped => format!("{name}: stopped"),
        State::Broken(reason) => format!("{name}: broken: {reason}"),
        State::NotLoaded => format!(
            "{name}: not loaded: {}",
            match context.platform {
                Platform::Systemd if !context.system.machine().systemd =>
                    "systemd does not run here",
                Platform::Launchd => "nobody is logged in to this account's desktop",
                Platform::Systemd =>
                    "there is no user bus; log in, or ask an administrator for loginctl enable-linger",
            }
        ),
    };
    if entry.restart_due {
        text += &format!(
            "\n  A restart is due: version {} is installed now ({} restart {}).",
            entry.installed_version.as_deref().unwrap_or("unknown"),
            context.command,
            entry.service.kind.word()
        );
    }
    if entry.edited {
        text += "\n  Its unit file was edited since Tether wrote it.";
    }
    if entry.crashing {
        text += &format!(
            "\n  Crashing: started {} times, last {}.",
            entry.runs,
            entry.last_exit.as_deref().unwrap_or("exit unknown")
        );
        if let Some(line) = &entry.last_line {
            text += &format!("\n  Last log line: {line}");
        }
    } else if entry.state == State::Stopped
        && let Some(exit) = &entry.last_exit
    {
        text += &format!("\n  It last ended with {exit}.");
    }
    if let (Some(unit), State::Running | State::Stopped) = (&entry.unit, &entry.state) {
        text += &format!("\n  Unit: {}", context.shown(unit));
        if let Some(log) = entry.log() {
            text += &format!("\n  Log:  {}", context.shown(&log));
        }
    }
    text
}

/// `status`: prints every entry; exit 0 only when every installed service runs.
pub fn status(
    context: &Context,
    kinds: &[Kind],
    json_output: bool,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let entries = entries(context, kinds);
    let ok = entries
        .iter()
        .all(|entry| matches!(entry.state, State::NotInstalled | State::Running));
    let written = if json_output {
        let list: Vec<Value> = entries
            .iter()
            .map(|entry| entry_json(context, entry))
            .collect();
        writeln!(out, "{}", json!({"services": list, "ok": ok}))
    } else {
        entries
            .iter()
            .try_for_each(|entry| writeln!(out, "{}", entry_text(context, entry)))
    };
    written.map_err(|error| error.to_string())?;
    Ok(ok)
}

fn require(
    context: &Context,
    service: Option<Service>,
    kind: Kind,
) -> Result<(Service, Installed), String> {
    let Some(service) = service else {
        return Err(format!(
            "No {} service is installed. Install one with {} install {}.",
            kind.word(),
            context.command,
            kind.word()
        ));
    };
    let path = context.unit_path(&service);
    let text = files::read_own(&path, UNIT_LIMIT)?.unwrap_or_default();
    if unit::ownership(&text) == Ownership::Foreign {
        return Err(format!(
            "{} was not written by Tether, so Tether leaves it alone.",
            path.display()
        ));
    }
    let installed = unit::parse(context.platform, &text)
        .ok_or_else(|| format!("{} cannot be read.", path.display()))?;
    Ok((service, installed))
}

/// Starts an installed, stopped service and waits for the same sign of life `install` waits
/// for, which `sign` builds from the installed unit.
pub fn start<'s>(
    context: &Context,
    service: Option<Service>,
    kind: Kind,
    sign: &dyn Fn(&Installed) -> Result<Sign<'s>, String>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let (service, installed) = require(context, service, kind)?;
    check_program(&installed)?;
    if let Some(pid) = context.manager().query(&context.id(&service)).running() {
        return writeln!(
            out,
            "{} is running already (pid {pid}).",
            capitalized(kind.spoken())
        )
        .map_err(|error| error.to_string());
    }
    let sign = sign(&installed)
        .map_err(|error| format!("{} cannot start: {error}", capitalized(kind.spoken())))?;
    bring_up(context, &service, &installed, sign, out)
}

fn check_program(installed: &Installed) -> Result<(), String> {
    if installed.program.is_file() {
        return Ok(());
    }
    Err(format!(
        "Its program {} is gone. Install the service again from where the program is now.",
        installed.program.display()
    ))
}

/// Starts a service that is out and waits for its sign of life.
fn bring_up(
    context: &Context,
    service: &Service,
    installed: &Installed,
    mut sign: Sign,
    out: &mut dyn Write,
) -> Result<(), String> {
    let kind = service.kind;
    // Whatever answers now is not this service, and would answer for it.
    if let Some(taken) = (sign.occupied)() {
        return Err(format!(
            "{} cannot start: {taken}\nIt stays stopped.",
            capitalized(kind.spoken())
        ));
    }
    let attempt = SystemTime::now();
    context
        .manager()
        .start(&context.id(service), &context.unit_path(service))?;
    let started = come_up(
        context,
        service,
        Some(installed),
        (&mut *sign.ready, sign.started_by),
        sign.goal.as_ref(),
        attempt,
        READY_WITHIN,
    );
    match started {
        Ok((pid, reached)) => {
            let text = format!(
                "Started {} (pid {pid}).\n{}",
                kind.spoken(),
                link_line(context, kind, sign.goal.as_ref(), reached)
            );
            out.write_all(text.as_bytes())
                .map_err(|error| error.to_string())
        }
        Err(reason) => {
            let mut message = format!("{} did not start: {reason}.", capitalized(kind.spoken()));
            let lines = last_lines(context, service, Some(installed), 5, attempt);
            if !lines.is_empty() {
                message.push_str("\nIts last lines:\n");
                for line in &lines {
                    message.push_str("  ");
                    message.push_str(line);
                    message.push('\n');
                }
            }
            message.push_str(&format!("See {} logs {}.", context.command, kind.word()));
            Err(message)
        }
    }
}

/// Stops a service and waits for it, saying every ten seconds that it still waits.
pub fn stop(
    context: &Context,
    service: Option<Service>,
    kind: Kind,
    out: &mut dyn Write,
) -> Result<(), String> {
    let (service, installed) = require(context, service, kind)?;
    stop_and_wait(
        context,
        &service,
        kind.stop_timeout_for(&installed.arguments),
        out,
    )?;
    let again = match context.platform {
        Platform::Launchd => "at your next login",
        Platform::Systemd => "at your next login or boot",
    };
    writeln!(
        out,
        "Stopped. It starts again with {} start {} or {again}.",
        context.command,
        kind.word()
    )
    .map_err(|error| error.to_string())
}

/// Asks the service to stop and waits until its process is gone and the manager is done with
/// it, saying every ten seconds that it still waits. A service that is not loaded is out at once.
fn stop_and_wait(
    context: &Context,
    service: &Service,
    limit: Duration,
    out: &mut dyn Write,
) -> Result<(), String> {
    let manager = context.manager();
    let id = context.id(service);
    let query = manager.query(&id);
    if matches!(query.loaded, Loaded::NotLoaded | Loaded::NoSession) {
        return Ok(());
    }
    let pid = query.running();
    if let Some(pid) = pid {
        let _ = writeln!(
            out,
            "Stopping {} (pid {pid}); it may take up to {} to finish its cleanup.",
            service.kind.spoken(),
            spoken_duration(limit)
        );
        let _ = out.flush();
    }
    manager.request_stop(&id)?;
    let mut waited = Duration::ZERO;
    let mut said = Duration::ZERO;
    while !manager.stopped(&id, pid) {
        if waited >= limit + Duration::from_secs(15) {
            return Err(format!(
                "{} is still running{} after {}. It was told to stop and does not start again by itself; see {} status {}.",
                capitalized(service.kind.spoken()),
                pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default(),
                spoken_duration(waited),
                context.command,
                service.kind.word()
            ));
        }
        context.system.sleep(POLL);
        waited += POLL;
        if waited - said >= PROGRESS_EVERY {
            said = waited;
            let _ = writeln!(out, "Still stopping: {} so far.", spoken_duration(waited));
            let _ = out.flush();
        }
    }
    Ok(())
}

fn spoken_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 120 && seconds.is_multiple_of(60) {
        format!("{} minutes", seconds / 60)
    } else {
        format!("{seconds} seconds")
    }
}

/// Stops and starts again, so the program on disk now runs. What would keep it from starting is
/// looked for first, while it still runs.
pub fn restart<'s>(
    context: &Context,
    service: Option<Service>,
    kind: Kind,
    sign: &dyn Fn(&Installed) -> Result<Sign<'s>, String>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let (service, installed) = require(context, service, kind)?;
    check_program(&installed)?;
    let sign = sign(&installed).map_err(|error| {
        format!(
            "{} could not start again, so it was left as it is: {error}",
            capitalized(kind.spoken())
        )
    })?;
    stop_and_wait(
        context,
        &service,
        kind.stop_timeout_for(&installed.arguments),
        out,
    )?;
    bring_up(context, &service, &installed, sign, out)
}

/// What an installed unit runs, for a program about to be exchanged: only a unit Tether wrote
/// and nobody changed, because writing it again would lose the change.
pub fn unchanged(context: &Context, service: &Service) -> Result<Installed, String> {
    let (_, installed) = require(context, Some(service.clone()), service.kind)?;
    checked_own(&context.unit_path(service), false, "change")?;
    Ok(installed)
}

/// Writes the unit again with another program and everything else as it was. The running
/// service goes on; the manager starts `program` the next time it loads the unit, at the next
/// login at the latest.
pub fn repoint(context: &Context, service: &Service, program: &Path) -> Result<(), String> {
    let installed = unchanged(context, service)?;
    if installed.program == program {
        return Ok(());
    }
    files::text(program)?;
    let text = unit::render(
        context.platform,
        &Unit {
            label: context.id(service).trim_end_matches(".service").to_owned(),
            kind: service.kind,
            program: program.to_path_buf(),
            arguments: installed.arguments,
            environment: installed.environment,
            working_directory: context.home.home.clone(),
        },
    )?;
    files::write_private(&context.unit_path(service), &text)?;
    context.manager().reload();
    Ok(())
}

/// Stops the service and waits until its process is gone.
pub fn take_out(context: &Context, service: &Service, out: &mut dyn Write) -> Result<(), String> {
    let installed = require(context, Some(service.clone()), service.kind)?.1;
    let limit = service.kind.stop_timeout_for(&installed.arguments);
    stop_and_wait(context, service, limit, out)
}

/// A service that came up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Came {
    pub pid: u32,
    /// Whether it reached its [`Goal`]; `None` when it has none.
    pub reached: Option<bool>,
}

/// Loads the unit as it is on disk and waits at most `within` for each sign of life, then
/// until the process has kept running for `steady`. The service must be out.
pub fn bring_back(
    context: &Context,
    service: &Service,
    mut sign: Sign,
    within: Duration,
    steady: Duration,
) -> Result<Came, String> {
    let installed = require(context, Some(service.clone()), service.kind)?.1;
    check_program(&installed)?;
    if let Some(taken) = (sign.occupied)() {
        return Err(taken);
    }
    let attempt = SystemTime::now();
    let id = context.id(service);
    let manager = context.manager();
    manager.start(&id, &context.unit_path(service))?;
    let goal = sign.goal.map(|goal| Goal { within, ..goal });
    let (pid, reached) = come_up(
        context,
        service,
        Some(&installed),
        (&mut *sign.ready, sign.started_by),
        goal.as_ref(),
        attempt,
        within,
    )?;
    let mut waited = Duration::ZERO;
    while waited < steady {
        context.system.sleep(POLL);
        waited += POLL;
        if manager.query(&id).running() != Some(pid) {
            return Err(format!("it ended soon after it started (pid {pid})"));
        }
    }
    Ok(Came {
        pid,
        reached: reached.map(|reached| reached == Reached::Yes),
    })
}

/// Whether the process that runs the service now said it reached `goal`, and has not said since
/// that it was refused or lost it.
pub fn has_reached(context: &Context, service: &Service, goal: &Goal) -> bool {
    let Some(pid) = context.manager().query(&context.id(service)).running() else {
        return false;
    };
    let Ok((_, installed)) = require(context, Some(service.clone()), service.kind) else {
        return false;
    };
    let lines = said(
        context,
        service,
        Some(&installed),
        SystemTime::UNIX_EPOCH,
        pid,
    );
    lines
        .iter()
        .rev()
        .find_map(|line| {
            if line.contains(goal.reached_by) {
                return Some(true);
            }
            let ended = line.contains(goal.lost_by)
                || goal.refused_by.iter().any(|refused| line.contains(refused));
            ended.then_some(false)
        })
        .unwrap_or(false)
}

/// Prints the last lines, then (with `follow`) what comes, until `keep_going` says stop.
pub fn logs(
    context: &Context,
    service: Option<Service>,
    kind: Kind,
    lines: usize,
    follow: bool,
    keep_going: &dyn Fn() -> bool,
    out: &mut dyn Write,
) -> Result<(), String> {
    let (service, installed) = require(context, service, kind)?;
    match context.platform {
        Platform::Launchd => {
            let path = installed
                .option(LOG_FILE_OPTION)
                .map(PathBuf::from)
                .ok_or("This service writes no log file.")?;
            // Where the log ends now, before the last lines: nothing written meanwhile is missed.
            let from = log::position(&path);
            match log::tail(&path, lines) {
                Ok(found) => {
                    for line in found {
                        writeln!(out, "{line}").map_err(|error| error.to_string())?;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    writeln!(out, "{} holds nothing yet.", context.shown(&path))
                        .map_err(|error| error.to_string())?;
                }
                Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
            }
            if follow {
                log::follow(
                    &path,
                    from,
                    out,
                    &|duration| context.system.sleep(duration),
                    keep_going,
                )
                .map_err(|error| error.to_string())?;
            }
            Ok(())
        }
        Platform::Systemd => {
            let mut arguments = vec![
                "--user".to_owned(),
                "--unit".into(),
                context.id(&service),
                "--lines".into(),
                lines.to_string(),
                "--no-pager".into(),
                "--output".into(),
                "short-iso".into(),
            ];
            if follow {
                arguments.push("--follow".into());
                let status = std::process::Command::new(crate::manager::journalctl())
                    .args(&arguments)
                    .status()
                    .map_err(|error| format!("Could not run journalctl: {error}"))?;
                return if status.success() {
                    Ok(())
                } else {
                    Err("journalctl failed.".into())
                };
            }
            let ran = context.system.run(crate::manager::journalctl(), &arguments);
            if !ran.success {
                return Err(format!("journalctl failed: {}", ran.stderr.trim()));
            }
            out.write_all(ran.stdout.as_bytes())
                .map_err(|error| error.to_string())
        }
    }
}

/// What `remove` leaves in place: a description and a path.
pub type Kept = (String, PathBuf);

/// Stops the service, waits, removes its unit and says what stays. `remove_log` removes the
/// log and its older file too. State is never removed.
pub fn remove(
    context: &Context,
    service: Option<Service>,
    kind: Kind,
    force: bool,
    remove_log: bool,
    out: &mut dyn Write,
) -> Result<(), String> {
    let Some(service) = service else {
        return writeln!(
            out,
            "No {} service is installed; nothing to remove.",
            kind.word()
        )
        .map_err(|error| error.to_string());
    };
    let path = context.unit_path(&service);
    let Some(text) = checked_own(&path, force, "remove")? else {
        return writeln!(
            out,
            "No {} service is installed; nothing to remove.",
            kind.word()
        )
        .map_err(|error| error.to_string());
    };
    let installed = unit::parse(context.platform, &text).unwrap_or_default();
    stop_and_wait(
        context,
        &service,
        kind.stop_timeout_for(&installed.arguments),
        out,
    )?;
    context.manager().disable(&context.id(&service));
    files::remove(&path)?;
    context.manager().forget(&context.id(&service));
    let mut message = format!(
        "Removed {} service: {}.\n",
        kind.word(),
        context.shown(&path)
    );
    let mut kept: Vec<Kept> = Vec::new();
    if let Some(state) = state_folder(context, kind, &installed) {
        kept.push(("Its state".into(), state));
    }
    if kind == Kind::Hub && kind.runs_devices(&installed.arguments) {
        let folder = installed
            .option("--mac-state-dir")
            .map_or_else(|| context.home.default_mac_state(), PathBuf::from);
        kept.push(("This Mac's state".into(), folder));
    }
    if let Some(token) = installed.option("--hub-token-file") {
        kept.push(("The Mac's token file".into(), PathBuf::from(token)));
    }
    if let Some(log) = installed.option(LOG_FILE_OPTION).map(PathBuf::from) {
        if remove_log {
            files::remove(&log)?;
            files::remove(&log::older(&log))?;
            message += &format!("Removed its log, {}.\n", context.shown(&log));
        } else if log.exists() {
            kept.push(("Its log (remove it with --log)".into(), log));
        }
    }
    let edited = edited_copy(&path);
    if edited.exists() {
        kept.push(("An edited copy of its unit".into(), edited));
    }
    if !kept.is_empty() {
        message += "Kept:\n";
        for (what, path) in kept {
            message += &format!("  {what}: {}\n", path.display());
        }
    }
    out.write_all(message.as_bytes())
        .map_err(|error| error.to_string())
}

/// The state folder a unit's program uses, from its options, its environment or the default.
pub fn state_folder(context: &Context, kind: Kind, installed: &Installed) -> Option<PathBuf> {
    let option = match kind {
        Kind::Hub => installed.option("--state-dir"),
        Kind::Mac => installed.option("--state-dir"),
        Kind::Workers => None,
    };
    if let Some(folder) = option {
        return Some(PathBuf::from(folder));
    }
    match kind {
        Kind::Hub => Some(
            installed
                .variable("TETHER_HUB_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| context.home.default_hub_state()),
        ),
        Kind::Mac => Some(context.home.default_mac_state()),
        Kind::Workers => None,
    }
}

#[cfg(test)]
mod tests;
