//! `tether-fleet doctor service` and `doctor --fix`: what `tether service status` knows, plus the
//! problems a service can have around it, and attended repairs from a closed list.
//!
//! The repairs change only Tether's own files and services: the permission of its private files
//! and folders (never through a link, never another user's), a socket whose process is gone, a
//! unit whose program moved, a stopped service. Nothing here installs, downloads, accepts a
//! licence, deletes devices or state, or changes a system setting.

use std::io::{BufRead, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use serde_json::json;
use tether_fleet_client::render::print_json;
use tether_service::command::{exit, moves_on_upgrade, stable_program};
use tether_service::files::{self, Problem};
use tether_service::manager::{Live, System, belongs_to};
use tether_service::ops::{self, Context, Entry, LOG_FILE_OPTION, State};
use tether_service::unit::Ownership;
use tether_service::unit::{self, Installed, Unit};
use tether_service::{Home, Identity, Kind, Platform};

use super::{Check, Status};

pub const USAGE: &str = "Usage: tether-fleet doctor service [--json]
       tether-fleet doctor --fix [service|permissions|socket|program] [--yes]
doctor service checks the hub, Mac and workers services of this user: whether they run, the
permissions of their units, state folders, token files and logs, a program path that changes with
the next upgrade, and a Mac service that shares its socket with the Tether app.
--fix offers each repair it can make, one question at a time, showing exactly what it will do.
--yes makes the repairs without asking; every repair on the list loses nothing. It re-checks
afterwards and exits 1 when a check still fails.";

/// A repair `--fix` can make. Each one loses nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Repair {
    /// Sets the private mode on Tether's own file or folder.
    Tighten { path: PathBuf, folder: bool },
    /// Removes a socket file nothing listens on, whose process is gone.
    StaleSocket { path: PathBuf },
    /// Points a unit at the program's path now and restarts the service.
    ProgramMoved {
        entry: Box<ServiceRef>,
        program: PathBuf,
    },
    /// Starts a stopped service.
    Start { entry: Box<ServiceRef> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceRef {
    pub kind: Kind,
    pub suffix: Option<String>,
}

impl Repair {
    /// What the repair does, exactly, for the question.
    pub fn describe(&self) -> String {
        match self {
            Self::Tighten { path, folder } => format!(
                "chmod {} {}",
                if *folder { "700" } else { "600" },
                path.display()
            ),
            Self::StaleSocket { path } => format!("remove the stale socket {}", path.display()),
            Self::ProgramMoved { entry, program } => format!(
                "rewrite the {} service's unit to run {} and restart it",
                entry.kind.word(),
                program.display()
            ),
            Self::Start { entry } => format!("start the {} service", entry.kind.word()),
        }
    }

    /// The check the repair belongs to, for `--fix <check>`.
    fn check(&self) -> &'static str {
        match self {
            Self::Tighten { .. } => "permissions",
            Self::StaleSocket { .. } => "socket",
            Self::ProgramMoved { .. } => "program",
            Self::Start { .. } => "service",
        }
    }
}

/// A finding with the repair that fixes it, when there is one.
pub struct Finding {
    pub check: Check,
    pub repair: Option<Repair>,
}

fn finding(id: &'static str, status: Status, message: impl Into<String>) -> Finding {
    Finding {
        check: Check::new(id, status, message),
        repair: None,
    }
}

/// The services of the build `executable` belongs to, by the rule `tether service` uses: the
/// variable, else the app bundle around the program.
pub(crate) fn context<'a>(
    system: &'a dyn System,
    executable: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Result<Context<'a>, String> {
    let home = Home::from_environment(variable).ok_or("HOME is not set to an absolute folder.")?;
    Ok(Context {
        platform: Platform::current(),
        home,
        identity: Identity::for_program(executable, variable),
        system,
        user: tether_service::user_name(variable),
        command: command_words(Platform::current(), Kind::Hub).into(),
    })
}

/// The words a person runs the service command with here: `tether service` on a Mac; on a Linux
/// machine, which has no `tether`, the program that runs the kind.
fn command_words(platform: Platform, kind: Kind) -> &'static str {
    match (platform, kind) {
        (Platform::Launchd, _) => "tether service",
        (Platform::Systemd, Kind::Workers) => crate::service::PROGRAM,
        (Platform::Systemd, _) => "tether-hub service",
    }
}

/// The Tether app's socket for this build: `~/Library/Application Support/<app>/mcp.sock`.
fn app_socket(context: &Context) -> PathBuf {
    context
        .home
        .home
        .join("Library/Application Support")
        .join(context.identity.display_name())
        .join("mcp.sock")
}

/// The process id in a socket's state file (`<socket>.state`), which the server writes.
fn state_pid(socket: &Path) -> Option<u32> {
    let mut name = socket.as_os_str().to_owned();
    name.push(".state");
    let text = files::read_own(Path::new(&name), 64 * 1024).ok()??;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("pid")?
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
}

/// The folder of a service's log, when it is the one Tether makes for its logs. A log elsewhere
/// sits in someone else's folder (`~/Library/Logs` itself, say), which doctor leaves alone.
fn own_log_folder(
    context: &Context,
    service: &tether_service::Service,
    log: &Path,
) -> Option<PathBuf> {
    let own = context
        .home
        .log_path(context.platform, &context.identity, service)?;
    let folder = own.parent()?;
    (log.parent() == Some(folder)).then(|| folder.to_path_buf())
}

/// Where a service's program went after an upgrade: a file of the same name on `path` that is
/// an executable regular file and says, asked for `--version`, that it is that program. Only
/// then may a unit point at it.
fn moved_program(installed: &Path, path: &str) -> Option<PathBuf> {
    let name = installed.file_name()?.to_str()?;
    path.split(':')
        .filter(|folder| folder.starts_with('/'))
        .map(|folder| Path::new(folder).join(name))
        .find(|candidate| is_program(candidate, name))
        .map(|found| stable_program(&found, Some(path)))
}

fn is_program(candidate: &Path, name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = std::fs::metadata(candidate) else {
        return false;
    };
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return false;
    }
    let answer = crate::probe::read(
        crate::probe::command(candidate).arg("--version"),
        std::time::Duration::from_secs(5),
        256,
    );
    matches!(answer, Some((true, text)) if text.split_whitespace().next() == Some(name))
}

/// Everything doctor finds about the services, in order.
pub fn findings(context: &Context) -> Vec<Finding> {
    let mut found = Vec::new();
    let entries = ops::entries(context, &Kind::ALL);
    if context.platform == Platform::Systemd && !context.system.machine().systemd {
        // Nothing is broken on a machine that has no service, only none can be installed.
        let installed = entries
            .iter()
            .any(|entry| entry.state != State::NotInstalled);
        let status = if installed {
            Status::Fail
        } else {
            Status::Warning
        };
        found.push(finding("systemd", status, ops::no_systemd(context)));
    }
    for entry in entries {
        service_findings(context, &entry, &mut found);
    }
    if context.platform == Platform::Launchd {
        found.extend(fseventsd(context.system));
    }
    found
}

fn reference(entry: &Entry) -> Box<ServiceRef> {
    Box::new(ServiceRef {
        kind: entry.service.kind,
        suffix: entry.service.suffix.clone(),
    })
}

fn service_findings(context: &Context, entry: &Entry, found: &mut Vec<Finding>) {
    let kind = entry.service.kind;
    let name = match &entry.service.suffix {
        Some(suffix) => format!("{} ({suffix})", kind.word()),
        None => kind.word().to_owned(),
    };
    let status = match &entry.state {
        State::NotInstalled => {
            found.push(finding(
                "service",
                Status::Ok,
                format!("No {name} service is installed."),
            ));
            return;
        }
        State::Running if entry.crashing => Finding {
            check: Check::new(
                "service",
                Status::Warning,
                format!(
                    "The {name} service runs but keeps crashing ({} starts, last {}).",
                    entry.runs,
                    entry.last_exit.as_deref().unwrap_or("exit unknown")
                ),
            ),
            repair: None,
        },
        State::Running if entry.restart_due => finding(
            "service",
            Status::Warning,
            format!(
                "The {name} service runs an older program than the one installed: {} restart {}.",
                command_words(context.platform, kind),
                kind.word()
            ),
        ),
        State::Running => finding(
            "service",
            Status::Ok,
            format!("The {name} service is running."),
        ),
        State::Stopped => Finding {
            check: Check::new(
                "service",
                Status::Fail,
                format!("The {name} service is installed but stopped."),
            ),
            repair: Some(Repair::Start {
                entry: reference(entry),
            }),
        },
        State::NotLoaded
            if context.platform == Platform::Systemd && !context.system.machine().systemd =>
        {
            finding(
                "service",
                Status::Fail,
                format!("The {name} service is installed, but systemd does not run here."),
            )
        }
        State::NotLoaded => finding(
            "service",
            Status::Fail,
            format!("The {name} service is installed, but nobody is logged in to run it."),
        ),
        State::Broken(reason) => {
            let installed = entry.installed.as_ref();
            let moved_to = installed.and_then(|installed| {
                moved_program(&installed.program, &std::env::var("PATH").ok()?)
            });
            Finding {
                check: Check::new(
                    "service",
                    Status::Fail,
                    format!("The {name} service is broken: {reason}."),
                ),
                repair: moved_to
                    .filter(|_| !installed.is_some_and(|installed| installed.program.is_file()))
                    .map(|program| Repair::ProgramMoved {
                        entry: reference(entry),
                        program,
                    }),
            }
        }
    };
    found.push(status);
    if entry.edited {
        found.push(finding(
            "service",
            Status::Warning,
            format!("The {name} service's unit was edited since Tether wrote it; install it again with --force to replace it."),
        ));
    }
    let Some(installed) = &entry.installed else {
        return;
    };
    if moves_on_upgrade(&installed.program) {
        found.push(finding(
            "program",
            Status::Warning,
            format!(
                "The {name} service runs {}, a path that changes with the next upgrade. Install it again from the program on your PATH.",
                installed.program.display()
            ),
        ));
    }
    // Tether's own private files and folders around the service.
    let mut private: Vec<(PathBuf, bool, &str)> = Vec::new();
    if let Some(unit) = &entry.unit {
        private.push((unit.clone(), false, "unit"));
    }
    if let Some(state) = ops::state_folder(context, kind, installed) {
        private.push((state, true, "state folder"));
    }
    if let Some(token) = installed.option("--hub-token-file") {
        private.push((PathBuf::from(token), false, "token file"));
    }
    if let Some(log) = installed.option(LOG_FILE_OPTION) {
        let log = PathBuf::from(log);
        if let Some(folder) = own_log_folder(context, &entry.service, &log) {
            private.push((folder, true, "log folder"));
        }
        private.push((log, false, "log"));
    }
    for (path, folder, what) in private {
        match files::inspect(&path, folder) {
            None => {}
            Some(problem @ Problem::Loose { .. }) => found.push(Finding {
                check: Check::new(
                    "permissions",
                    Status::Fail,
                    format!("The {name} service's {what} {} {problem}.", path.display()),
                ),
                repair: Some(Repair::Tighten { path, folder }),
            }),
            Some(problem) => found.push(finding(
                "permissions",
                Status::Fail,
                format!(
                    "The {name} service's {what} {} {problem}; Tether leaves it alone.",
                    path.display()
                ),
            )),
        }
    }
    if kind == Kind::Mac || installed.arguments.iter().any(|word| word == "--join") {
        socket_findings(context, entry, &name, found);
    }
}

fn socket_findings(context: &Context, entry: &Entry, name: &str, found: &mut Vec<Finding>) {
    let Some(installed) = &entry.installed else {
        return;
    };
    // A Mac for agents only opens no socket, so the app serving the default one is no conflict.
    if installed
        .arguments
        .iter()
        .any(|word| word == "--fleet-agents-only")
    {
        return;
    }
    let socket = installed
        .option("--socket")
        .map(PathBuf::from)
        .unwrap_or_else(|| app_socket(context));
    let answers = UnixStream::connect(&socket).is_ok();
    let owner = state_pid(&socket);
    // The service's own daemon is its child (or the service itself, after an exec).
    let ours = |pid: u32| {
        entry
            .pid
            .is_some_and(|service| belongs_to(context.system, pid, service))
    };
    match owner {
        Some(pid) if context.system.alive(pid) && !ours(pid) => found.push(finding(
            "socket",
            Status::Fail,
            format!(
                "The {name} service uses the socket {}, and another process (pid {pid}, likely the Tether app) serves it. Quit the app, or give the service its own --socket.",
                socket.display()
            ),
        )),
        _ if socket.exists() && !answers && owner.is_none_or(|pid| !context.system.alive(pid)) => found.push(Finding {
            check: Check::new(
                "socket",
                Status::Fail,
                format!("{} is left from a process that is gone.", socket.display()),
            ),
            repair: Some(Repair::StaleSocket { path: socket }),
        }),
        _ => {}
    }
}

/// fseventsd using more than 1 GB of memory slows every file watcher on the Mac. Read only: it
/// is the system's, and doctor never restarts it.
fn fseventsd(system: &dyn System) -> Option<Finding> {
    let ran = system.run("/bin/ps", &["-axo".into(), "rss=,comm=".into()]);
    if !ran.success {
        return None;
    }
    let kilobytes = ran.stdout.lines().find_map(|line| {
        let (rss, command) = line.trim().split_once(' ')?;
        command
            .trim()
            .ends_with("fseventsd")
            .then(|| rss.parse::<u64>().ok())
            .flatten()
    })?;
    (kilobytes > 1024 * 1024).then(|| {
        finding(
            "fseventsd",
            Status::Warning,
            format!(
                "fseventsd uses {:.1} GB of memory, which slows file watching on this Mac. A restart of the Mac clears it; doctor does not touch it.",
                kilobytes as f64 / (1024.0 * 1024.0)
            ),
        )
    })
}

/// Makes one repair.
pub fn apply(context: &Context, repair: &Repair, out: &mut dyn Write) -> Result<(), String> {
    match repair {
        Repair::Tighten { path, folder } => files::tighten(path, *folder),
        Repair::StaleSocket { path } => {
            if UnixStream::connect(path).is_ok() {
                return Err(format!(
                    "{} answers again; it is left in place.",
                    path.display()
                ));
            }
            let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
            use std::os::unix::fs::{FileTypeExt, MetadataExt};
            if !metadata.file_type().is_socket() || metadata.uid() != files::current_user() {
                return Err(format!(
                    "{} is not a socket of yours; it is left in place.",
                    path.display()
                ));
            }
            files::remove(path).map(drop)
        }
        Repair::ProgramMoved { entry, program } => {
            let service = tether_service::Service::new(entry.kind, entry.suffix.clone());
            let path = context.unit_path(&service);
            let text = files::read_own(&path, 256 * 1024)?.ok_or("The unit is gone.")?;
            if unit::ownership(&text) != Ownership::Own {
                return Err(format!(
                    "{} is not Tether's own unchanged unit; it is left alone.",
                    path.display()
                ));
            }
            let installed =
                unit::parse(context.platform, &text).ok_or("The unit cannot be read.")?;
            let unit = Unit {
                label: context.id(&service).trim_end_matches(".service").to_owned(),
                kind: entry.kind,
                program: program.clone(),
                arguments: installed.arguments,
                environment: installed.environment,
                working_directory: context.home.home.clone(),
            };
            files::write_private(&path, &unit::render(context.platform, &unit)?)?;
            ops::restart(context, Some(service), entry.kind, &steady, out)
        }
        Repair::Start { entry } => {
            let service = tether_service::Service::new(entry.kind, entry.suffix.clone());
            ops::start(context, Some(service), entry.kind, &steady, out)
        }
    }
}

/// Doctor cannot ask the Mac's or the hub's own option parser what the service prints when it
/// is up, so an attended start counts the service as up once it keeps running for a moment.
fn steady(_: &Installed) -> Result<ops::Sign<'static>, String> {
    Ok(ops::Sign::steady())
}

fn print(checks: &[&Check], as_json: bool) {
    if as_json {
        let items: Vec<_> = checks
            .iter()
            .map(|check| json!({"id": check.id, "status": check.label(), "message": check.message}))
            .collect();
        print_json(
            &json!({"service": items, "ok": checks.iter().all(|check| check.status != Status::Fail)}),
        );
    } else {
        println!("service:");
        for check in checks {
            println!("  {:7} {}", check.label(), check.message);
        }
    }
}

/// `doctor service` and `doctor --fix`; `words` come after `doctor`.
pub fn run(words: &[String]) -> Result<i32, String> {
    let mut as_json = false;
    let mut fix = false;
    let mut yes = false;
    let mut only = Vec::new();
    for word in words {
        match word.as_str() {
            "--json" => as_json = true,
            "--fix" => fix = true,
            "--yes" | "-y" => yes = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(exit::OK);
            }
            "service" if !fix && only.is_empty() => {}
            check @ ("service" | "permissions" | "socket" | "program") if fix => {
                only.push(check.to_owned())
            }
            other => return Err(format!("doctor service does not take {other}.\n{USAGE}")),
        }
    }
    if yes && !fix {
        return Err(format!("--yes goes with --fix.\n{USAGE}"));
    }
    tether_service::refuse_root(
        |name| std::env::var(name).ok(),
        &format!(
            "tether-fleet doctor {}",
            if fix { "--fix" } else { "service" }
        ),
    )?;
    let system = Live;
    let executable = std::env::current_exe().unwrap_or_default();
    let context = context(&system, &executable, &|name| std::env::var(name).ok())?;
    let found = findings(&context);
    if !fix {
        print(
            &found
                .iter()
                .map(|finding| &finding.check)
                .collect::<Vec<_>>(),
            as_json,
        );
        return Ok(
            if found
                .iter()
                .any(|finding| finding.check.status == Status::Fail)
            {
                exit::FAILED
            } else {
                exit::OK
            },
        );
    }
    let stdin = std::io::stdin();
    let mut answers = stdin.lock().lines();
    // With --json, stdout holds the JSON alone; the questions and what was done go to stderr.
    let mut out: Box<dyn Write> = if as_json {
        Box::new(std::io::stderr())
    } else {
        Box::new(std::io::stdout())
    };
    let repairs: Vec<Repair> = found
        .into_iter()
        .filter_map(|finding| finding.repair)
        .filter(|repair| only.is_empty() || only.iter().any(|check| check == repair.check()))
        .collect();
    if repairs.is_empty() {
        let _ = writeln!(out, "Nothing to repair.");
    }
    for repair in &repairs {
        let description = repair.describe();
        if !yes {
            let _ = write!(out, "Repair: {description}. Do it? [y/N] ");
            let _ = out.flush();
            let answer = answers.next().and_then(Result::ok).unwrap_or_default();
            if !matches!(answer.trim(), "y" | "Y" | "yes") {
                let _ = writeln!(out, "Left as it is.");
                continue;
            }
        }
        match apply(&context, repair, &mut out) {
            Ok(()) => {
                let _ = writeln!(out, "Done: {description}.");
            }
            Err(error) => {
                let _ = writeln!(out, "Could not {description}: {error}");
            }
        }
    }
    if !as_json {
        let _ = writeln!(out);
    }
    let after = findings(&context);
    print(
        &after
            .iter()
            .map(|finding| &finding.check)
            .collect::<Vec<_>>(),
        as_json,
    );
    Ok(
        if after
            .iter()
            .any(|finding| finding.check.status == Status::Fail)
        {
            exit::FAILED
        } else {
            exit::OK
        },
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tether_service::manager::fake::Fake;

    use super::*;

    fn bench<'a>(system: &'a Fake, home: &Path) -> Context<'a> {
        Context {
            platform: Platform::Launchd,
            home: Home {
                home: home.to_path_buf(),
                config_home: None,
                state_home: None,
            },
            identity: Identity::release(),
            system,
            user: "someone".into(),
            command: "tether service".into(),
        }
    }

    fn install_hub(context: &Context, program: &Path, state: &Path, token: &Path) {
        install_mac(context, program, state, token, &[]);
    }

    /// A Mac service joined to a hub, with `more` options after the usual ones.
    fn install_mac(context: &Context, program: &Path, state: &Path, token: &Path, more: &[&str]) {
        let mut ready = || -> Result<(), String> { Ok(()) };
        let mut arguments: Vec<String> = vec![
            "serve".into(),
            "--state-dir".into(),
            state.to_string_lossy().into_owned(),
            "--hub-token-file".into(),
            token.to_string_lossy().into_owned(),
            "--socket".into(),
            state.join("s.sock").to_string_lossy().into_owned(),
        ];
        arguments.extend(more.iter().map(|word| word.to_string()));
        let install = ops::Install {
            service: tether_service::Service::new(Kind::Mac, None),
            program: program.to_path_buf(),
            arguments,
            environment: Default::default(),
            what: "this Mac".into(),
            ready: &mut ready,
            force: false,
            notes: Vec::new(),
            goal: None,
            started_by: None,
            occupied: &mut || None,
        };
        ops::install(context, install, &mut Vec::new()).unwrap();
    }

    #[test]
    fn finds_and_repairs_loose_files_a_stale_socket_and_a_stopped_service() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("home");
        let program = folder.path().join("bin/tether");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = folder.path().join("state");
        std::fs::create_dir(&state).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
        let token = folder.path().join("token");
        std::fs::write(&token, "x").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        let fake = Fake::new();
        let context = bench(&fake, &home);
        install_hub(&context, &program, &state, &token);
        // A socket file nothing listens on.
        let socket = state.join("s.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let id = context.id(&tether_service::Service::new(Kind::Mac, None));
        fake.crash(&id, 1);

        let found = findings(&context);
        let repairs: Vec<&Repair> = found
            .iter()
            .filter_map(|finding| finding.repair.as_ref())
            .collect();
        assert!(repairs.contains(&&Repair::Tighten {
            path: state.clone(),
            folder: true
        }));
        assert!(repairs.contains(&&Repair::Tighten {
            path: token.clone(),
            folder: false
        }));
        assert!(repairs.contains(&&Repair::StaleSocket {
            path: socket.clone()
        }));
        assert!(
            repairs
                .iter()
                .any(|repair| matches!(repair, Repair::Start { .. }))
        );
        assert_eq!(
            Repair::Tighten {
                path: token.clone(),
                folder: false
            }
            .describe(),
            format!("chmod 600 {}", token.display())
        );

        for repair in repairs {
            apply(&context, repair, &mut Vec::new()).unwrap();
        }
        assert_eq!(
            std::fs::metadata(&state).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&token).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!socket.exists());
        assert!(fake.job(&id).unwrap().pid.is_some());
        assert!(
            findings(&context)
                .iter()
                .all(|finding| finding.check.status != Status::Fail)
        );
        // State itself is never removed.
        assert!(state.exists() && token.exists());
    }

    #[test]
    fn a_machine_without_systemd_is_not_ready_for_a_service() {
        let folder = tempfile::tempdir().unwrap();
        fn on_linux<'a>(system: &'a Fake, home: &Path) -> Context<'a> {
            Context {
                platform: Platform::Systemd,
                ..bench(system, home)
            }
        }
        let home = folder.path();
        let mut fake = Fake::new();
        assert!(
            findings(&on_linux(&fake, home))
                .iter()
                .all(|finding| finding.check.status == Status::Ok)
        );
        fake.machine = tether_service::wsl::Machine {
            wsl: Some(tether_service::wsl::Wsl::Two),
            systemd: false,
        };
        let found = findings(&on_linux(&fake, home));
        assert_eq!(found[0].check.id, "systemd");
        assert_eq!(found[0].check.status, Status::Warning);
        assert!(found[0].check.message.contains("/etc/wsl.conf"));

        // With a service that is meant to run, it is a failure.
        let program = folder.path().join("tether");
        std::fs::write(&program, "").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = folder.path().join("state");
        files::private_folder(&state).unwrap();
        let token = folder.path().join("token");
        files::write_private(&token, "x").unwrap();
        let running = Fake::new();
        install_mac(&on_linux(&running, home), &program, &state, &token, &[]);
        fake.no_session = true;
        let found = findings(&on_linux(&fake, home));
        assert_eq!(found[0].check.status, Status::Fail);
        assert!(found.iter().any(|finding| {
            finding.check.message == "The mac service is installed, but systemd does not run here."
        }));
    }

    #[test]
    fn a_mac_for_agents_only_does_not_blame_whatever_serves_its_socket() {
        // Another process serves the socket the unit names: a conflict for an ordinary Mac, and
        // none for one that runs Fleet's agents only, which opens no socket at all.
        let socket_finding = |more: &[&str]| {
            let folder = tempfile::tempdir().unwrap();
            let program = folder.path().join("tether");
            std::fs::write(&program, "").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let state = folder.path().join("state");
            files::private_folder(&state).unwrap();
            let token = folder.path().join("token");
            files::write_private(&token, "x").unwrap();
            let fake = Fake::new();
            let context = bench(&fake, &folder.path().join("home"));
            install_mac(&context, &program, &state, &token, more);
            // The other process: one the fake knows to be running, not the service's child.
            let pid = 9_999;
            fake.jobs.lock().unwrap().insert(
                "app".into(),
                tether_service::manager::fake::Job {
                    pid: Some(pid),
                    ..Default::default()
                },
            );
            files::write_private(&state.join("s.sock.state"), &format!("{{\"pid\": {pid}}}"))
                .unwrap();
            findings(&context)
                .into_iter()
                .find(|finding| finding.check.id == "socket")
                .map(|finding| finding.check.message)
        };
        assert!(
            socket_finding(&[]).is_some_and(|message| message.contains("another process")),
            "an ordinary Mac sees the conflict"
        );
        assert_eq!(
            socket_finding(&["--fleet-agent-access", "--fleet-agents-only"]),
            None
        );
    }

    #[test]
    fn never_changes_a_link_or_another_users_file() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("target");
        std::fs::write(&target, "x").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let fake = Fake::new();
        let context = bench(&fake, folder.path());
        assert!(
            apply(
                &context,
                &Repair::Tighten {
                    path: link,
                    folder: false
                },
                &mut Vec::new()
            )
            .is_err()
        );
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
        // A socket path that is a plain file is not removed.
        let plain = folder.path().join("plain.sock");
        std::fs::write(&plain, "").unwrap();
        assert!(
            apply(
                &context,
                &Repair::StaleSocket {
                    path: plain.clone()
                },
                &mut Vec::new()
            )
            .is_err()
        );
        assert!(plain.exists());
    }

    #[test]
    fn a_moved_program_is_found_on_the_path_and_the_unit_follows_it() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("home");
        let old = folder.path().join("Cellar/tether/1.0/bin/tether");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        let state = folder.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let token = folder.path().join("token");
        std::fs::write(&token, "x").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        let fake = Fake::new();
        let context = bench(&fake, &home);
        install_hub(&context, &old, &state, &token);
        let found = findings(&context);
        assert!(found.iter().any(
            |finding| finding.check.id == "program" && finding.check.status == Status::Warning
        ));
        let new = folder.path().join("bin/tether");
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let entry = ops::entries(&context, &[Kind::Mac]).remove(0);
        assert!(matches!(entry.state, State::Broken(_)));
        let repair = Repair::ProgramMoved {
            entry: reference(&entry),
            program: new.clone(),
        };
        apply(&context, &repair, &mut Vec::new()).unwrap();
        let entry = ops::entries(&context, &[Kind::Mac]).remove(0);
        assert_eq!(entry.installed.unwrap().program, new);
        assert_eq!(entry.state, State::Running);
    }

    /// Only the folder Tether makes for its logs is tightened; the folder around a log kept
    /// elsewhere is someone else's.
    #[test]
    fn tightens_only_tethers_own_log_folder() {
        let fake = Fake::new();
        let home = Path::new("/Users/someone");
        let context = bench(&fake, home);
        let service = tether_service::Service::new(Kind::Mac, None);
        let own = home.join("Library/Logs/Tether/mac.log");
        assert_eq!(
            own_log_folder(&context, &service, &own),
            Some(home.join("Library/Logs/Tether"))
        );
        for elsewhere in [
            "Library/Logs/mac.log",
            "Library/Logs/Other/mac.log",
            "mac.log",
        ] {
            assert_eq!(
                own_log_folder(&context, &service, &home.join(elsewhere)),
                None,
                "{elsewhere}"
            );
        }
    }

    /// A unit follows a moved program only to an executable file that says it is that program:
    /// not the first file of that name on PATH.
    #[test]
    fn a_moved_program_must_say_it_is_that_program() {
        let folder = tempfile::tempdir().unwrap();
        let script = |dir: &str, body: &str, mode: u32| {
            let path = folder.path().join(dir).join("tether");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        script("plain", "echo tether 1.0", 0o644);
        script("other", "echo something-else 1.0", 0o755);
        std::fs::create_dir_all(folder.path().join("folder/tether")).unwrap();
        let real = script("real", "echo tether 1.0", 0o755);
        let path = ["plain", "other", "folder", "real"]
            .iter()
            .map(|dir| folder.path().join(dir).to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":");
        let installed = Path::new("/opt/old/bin/tether");
        assert_eq!(moved_program(installed, &path), Some(real));
        let without_real = path.rsplit_once(':').unwrap().0;
        assert_eq!(moved_program(installed, without_real), None);
    }

    /// doctor finds a Debug build's services when it runs inside the Debug app, without the
    /// variable, as `tether service` does.
    #[test]
    fn doctor_finds_the_build_it_belongs_to() {
        let folder = tempfile::tempdir().unwrap();
        let contents = folder.path().join("Tether Debug.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>dev.tether.Tether.debug</string></dict></plist>",
        )
        .unwrap();
        let inside = contents.join("MacOS/tether-fleet");
        std::fs::write(&inside, "").unwrap();
        let fake = Fake::new();
        let variable = |name: &str| (name == "HOME").then(|| "/Users/someone".to_owned());
        let found = context(&fake, &inside, &variable).unwrap();
        assert_eq!(found.identity.display_name(), "Tether Debug");
        let outside = folder.path().join("tether-fleet");
        let found = context(&fake, &outside, &variable).unwrap();
        assert_eq!(found.identity.display_name(), "Tether");
    }

    #[test]
    fn warns_about_a_large_fseventsd_without_touching_it() {
        struct Ps(&'static str);
        impl System for Ps {
            fn run(&self, _: &str, _: &[String]) -> tether_service::manager::Ran {
                tether_service::manager::Ran {
                    success: true,
                    status: Some(0),
                    stdout: self.0.into(),
                    stderr: String::new(),
                }
            }
            fn sleep(&self, _: std::time::Duration) {}
            fn uid(&self) -> u32 {
                501
            }
            fn alive(&self, _: u32) -> bool {
                false
            }
        }
        let big = fseventsd(&Ps("  100 /usr/sbin/cfprefsd\n1572864 /System/Library/Frameworks/CoreServices.framework/Versions/A/Support/fseventsd\n")).unwrap();
        assert_eq!(big.check.status, Status::Warning);
        assert!(big.check.message.contains("1.5 GB"));
        assert!(big.repair.is_none());
        assert!(fseventsd(&Ps("20480 /usr/sbin/fseventsd\n")).is_none());
    }
}
