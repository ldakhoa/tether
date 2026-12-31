//! `tether service …` and `tether hub service …`: the hub, this Mac (`tether serve --hub …`) and
//! its workers as services of the logged-in user. The words and the unit come from
//! `tether_service`; this file checks each kind's options with the parser and the checks
//! `tether serve` and `tether hub serve` use, and says how to tell that the service is up.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tether_hub::command::Command;
use tether_service::Kind;
use tether_service::command::{self as service, Prepared, Problem, Situation, exit};
use tether_service::log::Capture;
use tether_service::manager::{Live, belongs_to};
use tether_service::workers::this_program;

use crate::spec::Action;
use crate::{Invocation, read_invocation};

/// Options holding a path, made absolute in the unit.
const HUB_PATHS: &[&str] = &[
    "--state-dir",
    "--web-root",
    "--tunnel",
    "--mac-state-dir",
    "--device-set",
    "--hub-token-file",
    "--hub-headers",
    "--socket",
];
const MAC_PATHS: &[&str] = &[
    "--state-dir",
    "--web-root",
    "--device-set",
    "--hub-token-file",
    "--hub-headers",
    "--socket",
];

/// Options that make the daemon a disposable worker: it ends by itself, with status 0, once its
/// leases are done, and a service manager does not start a cleanly ended service again.
const WORKER_OPTIONS: &[&str] = &[
    "--fleet-simulator",
    "--fleet-emulator",
    "--fleet-baseline",
    "--fleet-create",
    "--fleet-simulator-sandbox",
    "--fleet-simulator-sandbox-ports",
    "--fleet-prepare",
    "--fleet-worker-pool",
    "--fleet-worker-warm",
    "--fleet-worker-idle",
    "--fleet-worker-limit",
    "--fleet-agent-adb",
];

const WORKER_REASON: &str = "it makes a disposable worker that ends by itself after its leases, and a service is not started again after a clean end. Run disposable workers with tether service install workers <workers.json>.";

/// The line the daemon prints once it runs for agents only (`Daemon.swift`): it opens no
/// socket, so this is its sign of life.
const AGENTS_ONLY_STARTED: &str = "Fleet automation only. Pairing and local MCP are disabled.";

/// Options a unit must not carry.
const REFUSED: &[(&str, &str)] = &[
    (
        "--http-port",
        "it serves MCP with a bearer token that would have to be in the unit. Use the browser page or the hub instead.",
    ),
    (
        "--auth-token",
        "the token would be in the unit. A service reads its token from a file (--hub-token-file).",
    ),
    (
        "--url",
        "a service serves this Mac; it does not connect to another one.",
    ),
    ("--save-script", "a service runs no tool calls to save."),
    (
        "--log-file",
        "the service chooses its own log; its logs command shows it.",
    ),
];

/// Whether `args` is a service command, and the words after `service` with the kind a
/// `tether hub service` command is limited to.
pub fn words(args: &[String]) -> Option<(&[String], Option<Kind>)> {
    match args {
        [first, rest @ ..] if first == "service" => Some((rest, None)),
        [first, second, rest @ ..] if first == "hub" && second == "service" => {
            Some((rest, Some(Kind::Hub)))
        }
        _ => None,
    }
}

/// Runs a service command and returns its exit status.
pub fn run(words: &[String], only: Option<Kind>) -> i32 {
    let program = if only.is_some() {
        "tether hub service"
    } else {
        "tether service"
    };
    if words.is_empty()
        || words
            .iter()
            .any(|word| word == "--help" || word == "-h" || word == "help")
    {
        print!("{}", service::usage(program, only));
        return exit::OK;
    }
    let request = match service::parse(words, only) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("tether: {message}\n\n{}", service::usage(program, only));
            return exit::USAGE;
        }
    };
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    // The build this program belongs to: the variable, else the app bundle around it, so the
    // CLI inside a Debug app writes Debug names.
    service::run(
        &request,
        &prepare_here,
        service_identity(),
        program,
        &mut out,
        &mut err,
    )
}

/// `tether update`: Tether itself, and the services that run from the same installation.
pub fn update(words: &[String]) -> i32 {
    tether_update::command::run(words, service_identity(), &prepare_here)
}

/// Checks a service's options with this machine's environment.
fn prepare_here(
    kind: Kind,
    options: &[String],
    situation: &Situation,
) -> Result<Prepared<'static>, Problem> {
    prepare(kind, options, situation, &|name| {
        situation.variable(name, &environment)
    })
}

pub(crate) fn service_identity() -> Option<tether_service::Identity> {
    let executable = std::env::current_exe().ok()?;
    let app =
        tether_core::identity::AppIdentity::for_helper(&executable, |key| std::env::var(key).ok());
    Some(tether_service::Identity::resolving(Some(
        app.bundle_identifier(),
    )))
}

static CAPTURING: AtomicBool = AtomicBool::new(false);

/// `serve` and `hub serve` with `--log-file <path>`: takes the option out and sends this
/// process's output, and that of the daemon it starts, to the log. A macOS service runs them so,
/// because launchd keeps no log of its own.
pub fn log_capture(args: &mut Vec<String>) -> Result<Option<Capture>, String> {
    let serves = matches!(args.first().map(String::as_str), Some("serve"))
        || (args.first().is_some_and(|word| word == "hub")
            && args.get(1).is_some_and(|word| word == "serve"));
    if !serves {
        return Ok(None);
    }
    let Some(path) = tether_service::log::take_log_file(args)? else {
        return Ok(None);
    };
    let capture = tether_service::log::capture(&path, "tether", env!("CARGO_PKG_VERSION"))
        .map_err(|error| format!("could not open the log {}: {error}", path.display()))?;
    CAPTURING.store(true, Ordering::Relaxed);
    Ok(Some(capture))
}

/// Whether this process writes its own log, and so must supervise the daemon instead of
/// becoming it.
pub fn capturing() -> bool {
    CAPTURING.load(Ordering::Relaxed)
}

/// The command that restarts the installed service serving this Mac from `folder`: the Mac's own,
/// or a hub's that joins this Mac. None when neither is installed.
pub fn restart_command(folder: &Path) -> Option<String> {
    let variable = |name: &str| std::env::var(name).ok();
    let home = tether_service::Home::from_environment(variable)?;
    let identity = service_identity().unwrap_or_else(tether_service::Identity::release);
    restart_command_in(
        &home,
        &identity,
        tether_service::Platform::current(),
        folder,
    )
}

fn restart_command_in(
    home: &tether_service::Home,
    identity: &tether_service::Identity,
    platform: tether_service::Platform,
    folder: &Path,
) -> Option<String> {
    let default = home.default_mac_state();
    let suffix = tether_service::suffix_for(folder, Some(&default));
    let own = tether_service::Service::new(Kind::Mac, suffix.clone());
    if home.unit_path(platform, identity, &own).exists() {
        let named = suffix.map_or_else(String::new, |_| {
            format!(
                " --state-dir {}",
                crate::app::shell_word(&folder.to_string_lossy())
            )
        });
        return Some(format!("tether service restart mac{named}"));
    }
    let hub = tether_service::Service::new(Kind::Hub, None);
    let unit = std::fs::read_to_string(home.unit_path(platform, identity, &hub)).ok()?;
    let joins = unit.contains("--join")
        && if suffix.is_some() {
            unit.contains(&*folder.to_string_lossy())
        } else {
            !unit.contains("--mac-state-dir")
        };
    joins.then(|| "tether service restart hub".to_owned())
}

/// Interrupt and terminate, which a service's manager sends to stop it: either stops the
/// daemon `tether serve` supervises, and lets it finish its cleanup.
pub(crate) struct Stops {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

impl Stops {
    pub(crate) fn new() -> Result<Self, crate::session::Failure> {
        use tokio::signal::unix::{SignalKind, signal};
        let failed = |error: std::io::Error| {
            crate::session::Failure::new(crate::session::exit::FAILED, error.to_string())
        };
        Ok(Self {
            interrupt: signal(SignalKind::interrupt()).map_err(failed)?,
            terminate: signal(SignalKind::terminate()).map_err(failed)?,
        })
    }

    pub(crate) async fn recv(&mut self) -> Option<()> {
        tokio::select! {
            signal = self.interrupt.recv() => signal,
            signal = self.terminate.recv() => signal,
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// Reads the environment; tests give their own.
type Variable<'a> = &'a dyn Fn(&str) -> Option<String>;

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub(crate) fn prepare(
    kind: Kind,
    options: &[String],
    situation: &Situation,
    variable: Variable,
) -> Result<Prepared<'static>, Problem> {
    service::refuse_options(options, REFUSED).map_err(Problem::Usage)?;
    if kind != Kind::Workers {
        let refused: Vec<(&str, &str)> = WORKER_OPTIONS
            .iter()
            .map(|option| (*option, WORKER_REASON))
            .collect();
        service::refuse_options(options, &refused).map_err(Problem::Usage)?;
    }
    match kind {
        Kind::Hub => prepare_hub(options, situation, variable),
        Kind::Mac => prepare_mac(options, situation, variable),
        Kind::Workers => prepare_workers(options, situation),
    }
}

/// Parses `words` as a command line of `tether` and returns its action.
fn action(words: Vec<String>) -> Result<(Action, Option<PathBuf>), Problem> {
    match read_invocation(&words).map_err(Problem::Usage)? {
        Invocation::Run(command, parsed) => {
            let globals = crate::globals(command, &parsed).map_err(Problem::Usage)?;
            let built = (command.build)(&parsed).map_err(Problem::Usage)?;
            Ok((built.action, globals.options.socket))
        }
        Invocation::Help(_) | Invocation::Version => Err(Problem::Usage(
            "Give the options of the service, not --help.".into(),
        )),
    }
}

/// The socket the parser resolved (`TETHER_MCP_SOCKET` included) goes into the unit as
/// `--socket`, so the service uses the one the person chose.
fn with_socket(mut options: Vec<String>, socket: &Path, variable: Variable) -> Vec<String> {
    if variable(tether_mcp::SOCKET_ENVIRONMENT_KEY).is_some_and(|path| !path.is_empty())
        && service::option(&options, "--socket").is_none()
    {
        options.extend(["--socket".to_owned(), socket.to_string_lossy().into_owned()]);
    }
    options
}

fn with_detached(mut options: Vec<String>) -> Vec<String> {
    if !options.iter().any(|word| word == "--detached") {
        options.push("--detached".into());
    }
    options
}

fn prepare_hub(
    options: &[String],
    situation: &Situation,
    variable: Variable,
) -> Result<Prepared<'static>, Problem> {
    let options = service::absolute_options(options, HUB_PATHS, &home());
    let mut words = vec!["hub".to_owned(), "serve".to_owned()];
    words.extend(options.iter().cloned());
    let not_hub = || Problem::Usage("These are not options of tether hub serve.".into());
    let (Action::Hub(request), socket) = action(words)? else {
        return Err(not_hub());
    };
    if !matches!(request.command, Command::Serve) {
        return Err(not_hub());
    }
    if situation.system && request.mac.is_some() {
        return Err(Problem::Usage(
            "A system unit runs the hub alone, without --join: install each Mac as its own service with tether service install mac.".into(),
        ));
    }
    let program = this_program()?;
    let settings = request.settings.clone().with_environment(variable);
    let settings = tether_hub::service::check(settings, &program, situation)?;
    let mut arguments = vec!["hub".to_owned(), "serve".to_owned()];
    let mut notes = Vec::new();
    if let Some(mac) = &request.mac {
        // The hub gives its own Mac the address and a token file when it starts, as
        // `hub serve --join` does, so the Mac's options are checked as that joined Mac.
        let joined = crate::serve::Request {
            hub: Some(String::new()),
            ..(**mac).clone()
        };
        let machine = plan_mac(&joined, socket, situation, variable)?;
        arguments.extend(with_socket(
            with_detached(options),
            &machine.socket,
            variable,
        ));
        notes.push("This Mac joins the hub as part of the same service; do not install a mac service beside it.".into());
    } else {
        arguments.extend(options);
    }
    Ok(tether_hub::service::prepared(
        program, arguments, settings, notes,
    ))
}

/// Checks `tether serve` options for a service: joined to a hub with a private token file, the
/// daemon found, and the socket free (an update finds its own service on it).
fn check_mac(
    request: &crate::serve::Request,
    socket: Option<PathBuf>,
    situation: &Situation,
    variable: Variable,
) -> Result<crate::app::Machine, Problem> {
    if request.hub.is_none() {
        return Err(Problem::Usage("A Mac runs as a service to join a hub: give --hub <address> and --hub-token-file <path>.".into()));
    }
    let Some(token) = &request.hub_token_file else {
        return Err(Problem::Usage("Give the Mac's token in a file with --hub-token-file <path> (mode 600). A service never carries TETHER_HUB_TOKEN.".into()));
    };
    service::check_private_file(Path::new(token), "The token file")?;
    plan_mac(request, socket, situation, variable)
}

/// Finds the daemon and plans `tether serve` as it would start, refusing what it would refuse.
/// A server on the socket is a conflict unless it belongs to an installed service of this kind
/// that runs now (an update replaces it); `print` starts nothing and does not ask.
fn plan_mac(
    request: &crate::serve::Request,
    socket: Option<PathBuf>,
    situation: &Situation,
    variable: Variable,
) -> Result<crate::app::Machine, Problem> {
    // Without --socket, the one the service itself would find: an installed one does not see the
    // person's TETHER_MCP_SOCKET.
    let socket = match socket {
        Some(socket) => socket,
        None => {
            let executable = std::env::current_exe().unwrap_or_default();
            let identity = tether_core::identity::AppIdentity::for_helper(&executable, variable);
            std::path::absolute(tether_mcp::socket_path(&identity, variable))
                .map_err(|error| Problem::Failed(error.to_string()))?
        }
    };
    let options = crate::session::Options {
        socket: Some(socket),
        url: None,
        auth_token: None,
        no_launch: true,
        timeout: std::time::Duration::from_secs(30),
        verbose: false,
        agent: None,
    };
    let mut machine = crate::app::Machine::live(&options);
    machine.state = if request.fleet_agents_only {
        // A Mac for agents only never opens the socket, so whatever serves it (the Tether app)
        // is no conflict.
        Box::new(|| None)
    } else {
        without_own(machine.state, situation, |pid, service| {
            belongs_to(&Live, pid, service)
        })
    };
    let daemon = crate::serve::find_daemon(&machine.executable, variable);
    // A settings file the service would refuse at its start is named now. Each start reads it
    // again, so nothing of it goes into the unit.
    let (request, _) = crate::mac_settings::resolve(request, &variable).map_err(Problem::Failed)?;
    crate::serve::plan(&request, false, &machine, daemon).map_err(|failure| {
        if failure.code == crate::session::exit::USAGE {
            Problem::Usage(failure.message)
        } else {
            Problem::Failed(failure.message)
        }
    })?;
    Ok(machine)
}

type ServerState = Box<dyn Fn() -> Option<tether_core::statefile::ServerState>>;

/// The server on the socket, unless it is (or was started by) one of the running services in
/// `situation`; `print` sees none.
fn without_own(
    state: ServerState,
    situation: &Situation,
    belongs: impl Fn(u32, u32) -> bool + 'static,
) -> ServerState {
    if situation.print_only {
        return Box::new(|| None);
    }
    let running = situation.running.clone();
    Box::new(move || {
        state().filter(|server| {
            let Ok(pid) = u32::try_from(server.pid) else {
                return true;
            };
            !running.iter().any(|&service| belongs(pid, service))
        })
    })
}

/// What `install mac` waits for once the socket answers: the hub taking this Mac, as the daemon
/// says it in its log (`DaemonHub.swift`). A refusal ends the wait: waiting will not fix it.
pub(crate) fn joined(hub: &str) -> tether_service::ops::Goal {
    tether_service::ops::Goal {
        reached: format!("joined to {hub}"),
        pending: format!("not joined to {hub} yet"),
        reached_by: "Joined the fleet hub at",
        refused_by: &["refused this Mac:", "Cannot join the fleet hub"],
        lost_by: "Lost the fleet hub at",
        within: std::time::Duration::from_secs(30),
    }
}

fn prepare_mac(
    options: &[String],
    situation: &Situation,
    variable: Variable,
) -> Result<Prepared<'static>, Problem> {
    let options = service::absolute_options(options, MAC_PATHS, &home());
    let mut words = vec!["serve".to_owned()];
    words.extend(options.iter().cloned());
    let (Action::Serve(request), socket) = action(words)? else {
        return Err(Problem::Usage(
            "These are not options of tether serve.".into(),
        ));
    };
    let machine = check_mac(&request, socket, situation, variable)?;
    let mut arguments = vec!["serve".to_owned()];
    arguments.extend(with_socket(
        with_detached(options),
        &machine.socket,
        variable,
    ));
    let socket = machine.socket.clone();
    let ready = {
        let socket = socket.clone();
        move || {
            UnixStream::connect(&socket)
                .map(drop)
                .map_err(|_| "its socket does not answer yet".to_owned())
        }
    };
    let agents_only = request.fleet_agents_only;
    let occupied = move || {
        (!agents_only && UnixStream::connect(&socket).is_ok()).then(|| {
            format!(
                "something serves {} already (the Tether app, or tether serve in a terminal). Quit it, or give the service its own --socket.",
                socket.display()
            )
        })
    };
    let hub = request.hub.clone().unwrap_or_default();
    Ok(Prepared {
        program: this_program()?,
        arguments,
        what: if agents_only {
            "this Mac, for agents only".into()
        } else {
            "this Mac".into()
        },
        ready: Box::new(ready),
        started_by: agents_only.then_some(AGENTS_ONLY_STARTED),
        occupied: Box::new(occupied),
        notes: Vec::new(),
        state: request.state_dir.as_deref().map(PathBuf::from),
        default_state: tether_service::Home::from_environment(variable)
            .map(|home| home.default_mac_state()),
        goal: Some(joined(&hub)),
    })
}

fn prepare_workers(
    options: &[String],
    situation: &Situation,
) -> Result<Prepared<'static>, Problem> {
    let (file, rest) =
        tether_service::workers::file(options, &home(), "tether service install workers")?;
    tether_service::workers::present(&file, situation)?;
    tether_service::workers::prepared(fleet_program()?, &file, rest, situation)
}

/// `tether-fleet`, which runs the workers: the one beside this program, else the one on PATH.
pub(crate) fn fleet_program() -> Result<PathBuf, String> {
    let beside = this_program()?.with_file_name("tether-fleet");
    if beside.is_file() {
        return Ok(beside);
    }
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|folder| folder.starts_with('/'))
        .map(|folder| Path::new(folder).join("tether-fleet"))
        .find(|path| path.is_file())
        .ok_or_else(|| "tether-fleet is neither beside tether nor on PATH.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn check(kind: Kind, options: &[&str]) -> Result<Prepared<'static>, Problem> {
        prepare(kind, &strings(options), &Situation::default(), &environment)
    }

    fn failure(result: Result<Prepared<'static>, Problem>) -> Problem {
        match result {
            Ok(prepared) => panic!("expected a refusal, got {:?}", prepared.arguments),
            Err(problem) => problem,
        }
    }

    #[test]
    fn the_restart_command_names_the_service_that_serves_the_folder() {
        use tether_service::{Home, Identity, Platform, Service, suffix_for};
        let root = tempfile::tempdir().unwrap();
        let home = Home {
            home: root.path().to_owned(),
            config_home: None,
            state_home: None,
        };
        let identity = Identity::release();
        let own = home.default_mac_state();
        let other = root.path().join("other mac");
        for platform in [Platform::Launchd, Platform::Systemd] {
            let command = |folder: &Path| restart_command_in(&home, &identity, platform, folder);
            let install = |kind, suffix, text: &str| {
                let path = home.unit_path(platform, &identity, &Service::new(kind, suffix));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, text).unwrap();
                path
            };
            assert_eq!(command(&own), None);
            // A hub that does not serve this Mac is not the one to restart.
            let hub = install(Kind::Hub, None, "hub serve");
            assert_eq!(command(&own), None);
            std::fs::write(&hub, "hub serve --join").unwrap();
            assert_eq!(command(&own).unwrap(), "tether service restart hub");
            assert_eq!(command(&other), None);
            let folder = other.to_string_lossy();
            std::fs::write(&hub, format!("hub serve --join --mac-state-dir {folder}")).unwrap();
            assert_eq!(command(&own), None);
            assert_eq!(command(&other).unwrap(), "tether service restart hub");
            // The Mac's own service comes first, and one for another folder is named by it.
            install(Kind::Mac, None, "serve");
            assert_eq!(command(&own).unwrap(), "tether service restart mac");
            install(Kind::Mac, suffix_for(&other, Some(&own)), "serve");
            assert_eq!(
                command(&other).unwrap(),
                format!(
                    "tether service restart mac --state-dir {}",
                    crate::app::shell_word(&folder)
                )
            );
        }
    }

    #[test]
    fn finds_service_commands() {
        let args = strings(&["service", "status"]);
        assert_eq!(words(&args), Some((&args[1..], None)));
        let args = strings(&["hub", "service", "print"]);
        assert_eq!(words(&args), Some((&args[2..], Some(Kind::Hub))));
        assert_eq!(words(&strings(&["hub", "serve"])), None);
    }

    #[test]
    fn refuses_options_that_would_put_a_secret_in_the_unit() {
        for option in ["--http-port", "--auth-token", "--url", "--log-file"] {
            let problem = failure(check(Kind::Mac, &[option, "x"]));
            assert!(matches!(problem, Problem::Usage(_)), "{problem:?}");
            assert!(
                problem
                    .message()
                    .starts_with(&format!("A service cannot run with {option}")),
                "{problem:?}"
            );
        }
    }

    #[test]
    fn a_mac_service_must_join_a_hub_with_a_private_token_file() {
        let problem = failure(check(Kind::Mac, &[]));
        assert!(problem.message().contains("--hub <address>"), "{problem:?}");
        assert!(matches!(problem, Problem::Usage(_)));
        let problem = failure(check(Kind::Mac, &["--hub", "https://fleet.example.com"]));
        assert!(
            problem.message().contains("--hub-token-file"),
            "{problem:?}"
        );
        let folder = tempfile::tempdir().unwrap();
        let token = folder.path().join("token");
        std::fs::write(&token, "x").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        let problem = failure(check(
            Kind::Mac,
            &[
                "--hub",
                "https://fleet.example.com",
                "--hub-token-file",
                token.to_str().unwrap(),
            ],
        ));
        assert!(
            problem.message().contains("is open to others"),
            "{problem:?}"
        );
        assert!(matches!(problem, Problem::Failed(_)));
    }

    #[test]
    fn hub_options_are_checked_by_the_hub_parser() {
        let problem = failure(check(Kind::Hub, &["--no-such-option"]));
        assert!(
            problem.message().contains("--no-such-option"),
            "{problem:?}"
        );
        assert!(matches!(problem, Problem::Usage(_)), "{problem:?}");
        let problem = failure(check(Kind::Hub, &["--listen", "not an address"]));
        assert!(!problem.message().is_empty());
    }

    #[test]
    fn service_preflight_uses_the_page_beside_the_installed_hub() {
        use tether_service::manager::fake::Fake;
        use tether_service::ops::Context;
        use tether_service::unit::Installed;
        use tether_service::{Home, Identity, Platform};

        let bench = Bench::new();
        let root = bench.folder.path();
        let fake = Fake::new();
        let context = Context {
            platform: Platform::Launchd,
            home: Home {
                home: root.to_owned(),
                config_home: None,
                state_home: None,
            },
            identity: Identity::release(),
            system: &fake,
            user: "someone".into(),
            command: "tether service".into(),
        };
        let good = root.join("bin/tether");
        let bad = root.join("other/bin/tether-hub");
        for program in [&good, &bad] {
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(program, "").unwrap();
        }
        // The other installation has an index, but it points outside its page folder.
        std::fs::create_dir(root.join("other/web")).unwrap();
        std::os::unix::fs::symlink("../../web/index.html", root.join("other/web/index.html"))
            .unwrap();
        let state = root.join("hub");
        let mut installed = Installed {
            program: bad.clone(),
            arguments: strings(&["serve", "--state-dir", &bench.path("hub")]),
            ..Installed::default()
        };
        let Err(denied) = service::sign(&context, Kind::Hub, &installed, &prepare_here) else {
            panic!("the installed hub would reject its bundled page at startup");
        };
        assert!(denied.contains("index.html"), "{denied}");
        assert!(!state.exists());

        installed
            .arguments
            .extend(strings(&["--web-root", &bench.path("web")]));
        service::sign(&context, Kind::Hub, &installed, &prepare_here).unwrap();

        // In the other direction a broken page beside the controlling command is immaterial.
        installed.program = good;
        installed.arguments = strings(&["hub", "serve", "--state-dir", &bench.path("hub")]);
        service::sign(
            &context,
            Kind::Hub,
            &installed,
            &|kind, options, situation| {
                let settings = tether_hub::command::Settings::for_folder(&state);
                tether_hub::service::check(settings, &bad, situation)?;
                prepare_here(kind, options, situation)
            },
        )
        .unwrap();
        assert!(fake.calls().is_empty());
    }

    /// A folder with a stand-in daemon, a web root and room for the hub's state.
    struct Bench {
        folder: tempfile::TempDir,
        daemon: PathBuf,
    }

    impl Bench {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let daemon = folder.path().join("tether-daemon");
            std::fs::write(&daemon, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&daemon, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::create_dir(folder.path().join("web")).unwrap();
            std::fs::write(folder.path().join("web/index.html"), "<!doctype html>").unwrap();
            Self { folder, daemon }
        }

        fn path(&self, name: &str) -> String {
            self.folder.path().join(name).to_string_lossy().into_owned()
        }

        /// The process's environment, with `TETHER_DAEMON` naming the stand-in.
        fn variable(&self) -> impl Fn(&str) -> Option<String> + '_ {
            move |name| {
                if name == "TETHER_DAEMON" {
                    Some(self.daemon.to_string_lossy().into_owned())
                } else {
                    std::env::var(name).ok()
                }
            }
        }

        fn joined_hub(
            &self,
            situation: &Situation,
            listen: &str,
        ) -> Result<Prepared<'static>, Problem> {
            let options = strings(&[
                "--join",
                "--state-dir",
                &self.path("hub"),
                "--socket",
                &self.path("s.sock"),
                "--web-root",
                &self.path("web"),
                "--listen",
                listen,
            ]);
            prepare(Kind::Hub, &options, situation, &self.variable())
        }
    }

    /// A joined hub gives its own Mac the hub's address and a token file when it starts, so the
    /// Mac's part is not asked for them. It is planned as `tether serve` would plan it, on the
    /// socket the options name, and runs detached so the service manager stops it.
    #[test]
    fn a_joined_hub_is_planned_as_its_mac_would_start() {
        let bench = Bench::new();
        let prepared = bench
            .joined_hub(&Situation::default(), "127.0.0.1:48640")
            .unwrap();
        let expected = strings(&[
            "hub",
            "serve",
            "--join",
            "--state-dir",
            &bench.path("hub"),
            "--socket",
            &bench.path("s.sock"),
            "--web-root",
            &bench.path("web"),
            "--listen",
            "127.0.0.1:48640",
            "--detached",
        ]);
        assert_eq!(prepared.arguments, expected);
        assert!(
            prepared
                .notes
                .iter()
                .any(|note| note.contains("do not install a mac service"))
        );
        // A system unit runs as another user on a server: no Mac joins it there.
        let system = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        let problem = failure(bench.joined_hub(&system, "127.0.0.1:48640"));
        assert!(matches!(problem, Problem::Usage(_)), "{problem:?}");
        assert!(problem.message().contains("without --join"), "{problem:?}");
    }

    /// The options of a dedicated Mac for agents only, as the guide shows them, with a private
    /// token file and its own socket.
    fn agents_only(bench: &Bench, more: &[&str]) -> Vec<String> {
        let token = bench.folder.path().join("token");
        std::fs::write(&token, "x").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut options = strings(&[
            "--hub",
            "https://fleet.example.com",
            "--hub-token-file",
            token.to_str().unwrap(),
            "--fleet-agent-access",
            "--fleet-agents-only",
            "--socket",
            &bench.path("s.sock"),
        ]);
        options.extend(strings(more));
        options
    }

    /// A Mac for agents only opens no socket. It comes up by the line the daemon prints, and
    /// whatever serves the socket (the Tether app on a dedicated Mac) is no conflict for it, while
    /// an ordinary Mac on the same socket is refused.
    #[test]
    fn a_mac_for_agents_only_ignores_the_socket_and_waits_for_its_line() {
        let bench = Bench::new();
        // The Tether app, in effect: a live server on the socket, with its state file.
        let socket = PathBuf::from(bench.path("s.sock"));
        let _app = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        tether_core::statefile::write_state(&socket, &server(std::process::id() as i32)).unwrap();

        let options = agents_only(&bench, &[]);
        let mut prepared = prepare(
            Kind::Mac,
            &options,
            &Situation::default(),
            &bench.variable(),
        )
        .unwrap();
        assert_eq!(prepared.started_by, Some(AGENTS_ONLY_STARTED));
        assert!(
            "Fleet automation only. Pairing and local MCP are disabled. Device data is retained."
                .contains(prepared.started_by.unwrap())
        );
        assert_eq!((prepared.occupied)(), None);
        assert!(prepared.goal.is_some());
        assert!(
            prepared
                .arguments
                .contains(&"--fleet-agents-only".to_owned())
        );

        let ordinary: Vec<String> = options
            .iter()
            .filter(|word| !word.starts_with("--fleet-agent"))
            .cloned()
            .collect();
        let problem = failure(prepare(
            Kind::Mac,
            &ordinary,
            &Situation::default(),
            &bench.variable(),
        ));
        assert!(problem.message().contains("already running"), "{problem:?}");
    }

    /// An ordinary Mac's socket that something serves after the old service stopped is named
    /// before the unit loads.
    #[test]
    fn an_ordinary_mac_names_what_serves_its_socket() {
        let bench = Bench::new();
        let options: Vec<String> = agents_only(&bench, &[])
            .into_iter()
            .filter(|word| !word.starts_with("--fleet-agent"))
            .collect();
        let mut prepared = prepare(
            Kind::Mac,
            &options,
            &Situation::default(),
            &bench.variable(),
        )
        .unwrap();
        assert_eq!(prepared.started_by, None);
        assert_eq!((prepared.occupied)(), None);
        let _terminal = std::os::unix::net::UnixListener::bind(bench.path("s.sock")).unwrap();
        let found = (prepared.occupied)().unwrap();
        assert!(
            found.contains("give the service its own --socket"),
            "{found}"
        );
    }

    /// A disposable worker ends by itself with status 0 and is not started again: a Mac or hub
    /// service refuses its options and names the workers service.
    #[test]
    fn worker_options_are_refused_for_a_mac_and_a_hub() {
        let bench = Bench::new();
        for option in WORKER_OPTIONS {
            for kind in [Kind::Mac, Kind::Hub] {
                let mut options = agents_only(&bench, &[option]);
                if *option != "--fleet-worker-warm" {
                    options.push("iPhone-17@iOS-26".into());
                }
                if kind == Kind::Hub {
                    options = strings(&["--join", option, "x"]);
                }
                let problem = failure(prepare(
                    kind,
                    &options,
                    &Situation::default(),
                    &bench.variable(),
                ));
                assert!(matches!(problem, Problem::Usage(_)), "{problem:?}");
                assert!(
                    problem.message().contains("tether service install workers"),
                    "{problem:?}"
                );
            }
        }
    }

    /// `print` creates nothing: the hub's state folder stays absent, while `install` makes it.
    #[test]
    fn print_creates_nothing() {
        let bench = Bench::new();
        let print = Situation {
            print_only: true,
            ..Situation::default()
        };
        bench.joined_hub(&print, "127.0.0.1:0").unwrap();
        assert!(!bench.folder.path().join("hub").exists());
        // Only activation needs the fixed port that the service manager checks.
        let local = Situation::default();
        let problem = failure(bench.joined_hub(&local, "127.0.0.1:0"));
        assert!(problem.message().contains("--listen"), "{problem:?}");
        assert!(!bench.folder.path().join("hub").exists());
        bench.joined_hub(&local, "127.0.0.1:48640").unwrap();
        assert!(bench.folder.path().join("hub").is_dir());
    }

    fn server(pid: i32) -> tether_core::statefile::ServerState {
        let mut state =
            tether_core::statefile::ServerState::current(tether_core::statefile::ServerSwitch::On);
        state.pid = pid;
        state
    }

    /// An update may find its own service (or the daemon it started) on the socket; any other
    /// server there is still a conflict.
    #[test]
    fn only_this_services_own_server_on_the_socket_is_no_conflict() {
        let found = || -> ServerState { Box::new(|| Some(server(4242))) };
        // 4242 is the daemon the service 100 started.
        let belongs = |pid: u32, service: u32| pid == service || (pid, service) == (4242, 100);
        let ours = Situation {
            running: vec![100],
            ..Situation::default()
        };
        assert_eq!(without_own(found(), &ours, belongs)(), None);
        let another = Situation {
            running: vec![200],
            ..Situation::default()
        };
        assert_eq!(
            without_own(found(), &another, belongs)().map(|state| state.pid),
            Some(4242)
        );
        assert_eq!(
            without_own(found(), &Situation::default(), belongs)().map(|state| state.pid),
            Some(4242)
        );
        let print = Situation {
            print_only: true,
            ..Situation::default()
        };
        assert_eq!(without_own(found(), &print, belongs)(), None);
    }

    /// Install waits for the hub to take this Mac, by the sentences the daemon prints.
    #[test]
    fn a_mac_waits_to_be_joined() {
        let goal = joined("https://fleet.example.com");
        assert_eq!(goal.reached, "joined to https://fleet.example.com");
        for line in [
            "Joined the fleet hub at https://fleet.example.com as Test Mac.",
            "Joined the fleet hub at https://fleet.example.com again, as Test Mac.",
        ] {
            assert!(line.contains(goal.reached_by));
        }
        for line in [
            "The fleet hub at https://fleet.example.com refused this Mac: the token is not valid",
            "Cannot join the fleet hub at https://fleet.example.com: the token is not valid",
        ] {
            assert!(
                goal.refused_by.iter().any(|words| line.contains(words)),
                "{line}"
            );
        }
        for line in [
            "Joining the fleet hub at https://fleet.example.com…",
            "Cannot reach the fleet hub at https://fleet.example.com: timed out. Trying again.",
        ] {
            assert!(!line.contains(goal.reached_by));
            assert!(!goal.refused_by.iter().any(|words| line.contains(words)));
            assert!(!line.contains(goal.lost_by));
        }
        let lost = "Lost the fleet hub at https://fleet.example.com: timed out. Trying again.";
        assert!(lost.contains(goal.lost_by));
    }

    /// An installed Mac is checked on the socket its unit gives it, whatever socket the person's
    /// shell names today.
    #[test]
    fn an_installed_mac_does_not_follow_the_shells_socket() {
        let bench = Bench::new();
        let other = bench.path("other.sock");
        let _other = std::os::unix::net::UnixListener::bind(&other).unwrap();
        let mut options = agents_only(&bench, &[]);
        options.truncate(4);
        let home = bench.folder.path().to_string_lossy().into_owned();
        let shell = |name: &str| match name {
            "TETHER_MCP_SOCKET" => Some(other.clone()),
            "HOME" => Some(home.clone()),
            _ => None,
        };
        let daemon = bench.daemon.to_string_lossy().into_owned();
        let installed = Situation {
            environment: Some(vec![("TETHER_DAEMON".into(), daemon)]),
            ..Situation::default()
        };
        let mut prepared = prepare(Kind::Mac, &options, &installed, &|name| {
            installed.variable(name, &shell)
        })
        .unwrap();
        assert_eq!((prepared.occupied)(), None);
        assert!(!prepared.arguments.contains(&other));
    }

    /// Every `--fleet-…` option either makes a disposable worker, which no service runs, or is
    /// named here as one a Mac keeps. A new one fails this test until someone decides.
    #[test]
    fn every_fleet_option_is_a_workers_or_a_macs() {
        const MACS: &[&str] = &[
            "--fleet-agent-access",
            "--fleet-agents-only",
            "--fleet-agent-files",
            "--fleet-agent-ports",
            "--fleet-agent-port-list",
            "--fleet-agent-screen",
            // Ends an idle emulator, not the daemon.
            "--fleet-avd-idle-exit",
        ];
        for command in ["serve", "hub"] {
            for option in crate::commands::find(command).unwrap().options {
                let long = format!("--{}", option.long);
                if long.starts_with("--fleet-") {
                    assert!(
                        MACS.contains(&long.as_str()) != WORKER_OPTIONS.contains(&long.as_str()),
                        "{long}"
                    );
                }
            }
        }
    }

    /// Every option of `serve` and `hub serve` (and the common ones) whose value is a path is
    /// made absolute in the unit, refused, or named here with the reason it is neither. A new
    /// path option fails this test until someone decides.
    #[test]
    fn every_path_option_is_made_absolute_or_refused() {
        // Options a unit never carries for another reason: (option, why).
        const NEITHER: &[(&str, &str)] = &[
            (
                "--config",
                "only hub access takes it, and the hub's parser refuses it with serve",
            ),
            (
                "--admission-command",
                "the hub takes only an absolute path, alone or first in a JSON list",
            ),
            (
                "--request",
                "it belongs to hub admission test, not to serve",
            ),
            (
                "--admin-password-file",
                "only hub init reads it, once, and the hub's parser refuses it with serve",
            ),
            (
                "--adb",
                "the daemon takes only an absolute path, or the word auto, which is no path",
            ),
        ];
        let refused = |long: &str| {
            REFUSED.iter().any(|(option, _)| *option == long) || WORKER_OPTIONS.contains(&long)
        };
        let decided = |long: &str, paths: &[&str]| {
            paths.contains(&long) || refused(long) || NEITHER.iter().any(|(o, _)| *o == long)
        };
        let is_path = |value: &str| {
            ["path", "file", "folder", "dir"]
                .iter()
                .any(|w| value.contains(w))
        };
        let mut missing = Vec::new();
        for (command, paths) in [("serve", MAC_PATHS), ("hub", HUB_PATHS)] {
            let cmd = crate::commands::find(command).unwrap();
            for opt in cmd.options.iter().chain(crate::spec::COMMON) {
                let long = format!("--{}", opt.long);
                if opt.value.is_some_and(is_path) && !decided(&long, paths) {
                    missing.push(format!("{command} {long}"));
                }
            }
        }
        // `hub serve` also takes `serve`'s options for its own Mac (`--join`).
        let serve = crate::commands::find("serve").unwrap();
        for opt in serve.options {
            let long = format!("--{}", opt.long);
            if opt.value.is_some_and(is_path) && !decided(&long, HUB_PATHS) {
                missing.push(format!("hub serve --join {long}"));
            }
        }
        assert!(
            missing.is_empty(),
            "path options nobody decided on: {missing:?}"
        );
    }

    /// `tether service` finds the build it belongs to by the same rule as every other `tether`
    /// command, so a Debug build's CLI finds the Debug build's services.
    #[test]
    fn the_service_identity_follows_the_cli() {
        let folder = tempfile::tempdir().unwrap();
        let contents = folder.path().join("Tether Debug.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>dev.tether.Tether.debug</string></dict></plist>
"#,
        )
        .unwrap();
        let inside = contents.join("MacOS/tether");
        std::fs::write(&inside, "").unwrap();
        let outside = folder.path().join("tether");
        std::fs::write(&outside, "").unwrap();
        let none = |_: &str| None;
        let named =
            |name: &str| (name == "TETHER_BUNDLE_ID").then(|| "dev.tether.Tether.qa".to_owned());
        for executable in [&inside, &outside] {
            for variable in [&none as &dyn Fn(&str) -> Option<String>, &named] {
                let cli = tether_core::identity::AppIdentity::for_helper(executable, variable);
                let service = tether_service::Identity::for_program(executable, variable);
                assert_eq!(cli.bundle_identifier(), service.bundle_identifier());
            }
        }
        assert_eq!(
            tether_service::Identity::for_program(&inside, none).bundle_identifier(),
            "dev.tether.Tether.debug"
        );
    }

    #[test]
    fn workers_need_their_file() {
        let problem = failure(check(Kind::Workers, &[]));
        assert!(
            problem.message().contains("Name the workers file"),
            "{problem:?}"
        );
        let problem = failure(check(Kind::Workers, &["/nonexistent/workers.json"]));
        assert!(
            problem.message().contains("There is no workers file"),
            "{problem:?}"
        );
    }
}
