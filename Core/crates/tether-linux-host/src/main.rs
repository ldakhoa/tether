//! The standalone host on Linux. `tether serve` runs it, and `tether-mcp` starts it when an agent
//! connects. It serves the same tools over the same socket as the host on a Mac, for the iOS
//! simulators of a separately installed x86sim launcher.
mod approvals;
mod options;
mod page;

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tether_core::device::{DeviceBackend, DeviceRegistry};
use tether_core::host::RecordingService;
use tether_core::server::AgentServer;
use tether_core::tools::ToolHost;
use tether_mcp::AppIdentity;
use tether_web_host::Feed;
use tether_x86sim::{LocalSimulators, Recordings};
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

use approvals::Approvals;
use options::{Options, Wanted};

/// Names the launcher when it is not on the PATH as `x86sim`.
const LAUNCHER_VARIABLE: &str = "TETHER_X86SIM";
/// The process that `tether serve` keeps over this one. Without it, nobody would stop this host.
const SUPERVISOR_VARIABLE: &str = "TETHER_SUPERVISOR_PID";

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("tether-linux-daemon: {message}");
            return ExitCode::from(2);
        }
    };
    let served = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
        .and_then(|runtime| runtime.block_on(serve(options)));
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("tether-linux-daemon: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(options: Options) -> Result<(), String> {
    let environment = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    let executable = std::env::current_exe().unwrap_or_default();
    let identity = AppIdentity::for_helper(&executable, environment);
    let home = PathBuf::from(environment("HOME").ok_or("HOME is not set.")?);
    let socket = options
        .socket
        .unwrap_or_else(|| tether_mcp::socket_path(&identity, environment));
    let state = options
        .state_dir
        .unwrap_or_else(|| identity.support_folder(&home).join("standalone"));

    // Before anything is written, so that a signal cannot leave the socket or the folder behind.
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|error| error.to_string())?;
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;

    private_folder(&state)?;
    let scratch = tempfile::Builder::new()
        .prefix("x86sim-")
        .tempdir_in(&state)
        .map_err(|error| format!("Cannot create a folder for screenshots: {error}"))?;

    let launcher = find_launcher(environment)?;
    let simulators = launcher.as_ref().map(|program| {
        Arc::new(LocalSimulators::new(
            program.clone(),
            scratch.path().to_owned(),
        ))
    });
    let backends = simulators
        .iter()
        .map(|simulators| simulators.clone() as Arc<dyn DeviceBackend>)
        .collect();

    let page = match page::open(&options.web, &executable, scratch.path().to_owned()).await {
        // Agents can work without the page nobody asked for by name.
        Err(problem) if options.web.wanted == Wanted::IfInstalled => {
            eprintln!("tether-linux-daemon: {problem}");
            None
        }
        page => page?,
    };
    let access = page.as_ref().map(tether_web_host::Page::access);
    let feed = Arc::new(Feed::new(&page::agent_setup(
        &executable,
        &socket,
        &identity,
    )));
    let attended = page::attended(options.detached);
    let approvals = Approvals::new(options.allow, attended, move |line| {
        if options.json {
            println!("{}", json!({"event": "approval", "message": line}));
        } else {
            println!("{line}");
        }
    });
    if attended {
        approvals.read_answers();
    }

    let mut host = ToolHost::new(DeviceRegistry::new(backends), approvals, feed.clone());
    host.headless = true;
    host.browser = access
        .clone()
        .map(|access| access as Arc<dyn tether_core::browser_host::BrowserHost>);
    host.recording = simulators.as_ref().map(|simulators| {
        let movies = home.join("Videos").join("Tether");
        Arc::new(Recordings::new(simulators.clone(), movies)) as Arc<dyn RecordingService>
    });
    let server = AgentServer::starting(host, socket, env!("CARGO_PKG_VERSION"));
    server.start().await.map_err(|error| error.to_string())?;
    announce(options.json, server.socket_path(), launcher.as_deref());

    let stop = CancellationToken::new();
    let serving = page.map(|page| {
        let screens = Arc::new(page::SimulatorScreens(simulators));
        tokio::spawn(page.serve(server.host().clone(), feed, screens, stop.clone()))
    });
    if let Some(access) = &access {
        page::announce(access, &options.web, options.json)?;
    }

    let supervisor = environment(SUPERVISOR_VARIABLE).and_then(|text| text.parse().ok());
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
        () = gone(supervisor) => {}
    }
    stop.cancel();
    if let Some(serving) = serving {
        // Long enough for the browsers to hear that the host stops.
        let _ = tokio::time::timeout(Duration::from_secs(2), serving).await;
    }
    server.stop().await;
    Ok(())
}

/// Makes the state folder, or checks that nobody else can read what goes through it.
fn private_folder(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(format!("Cannot create {}: {error}", path.display()));
        }
        _ => {}
    }
    let private = path.symlink_metadata().is_ok_and(|metadata| {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0
    });
    if private {
        Ok(())
    } else {
        Err(format!(
            "{} must be a folder that only you can open (chmod 700).",
            path.display()
        ))
    }
}

/// `$TETHER_X86SIM`, which has to exist when it is set, else `x86sim` on the PATH.
fn find_launcher(environment: impl Fn(&str) -> Option<String>) -> Result<Option<PathBuf>, String> {
    let runs = |path: &Path| {
        path.metadata()
            .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
    };
    if let Some(named) = environment(LAUNCHER_VARIABLE).map(PathBuf::from) {
        return if named.is_absolute() && runs(&named) {
            Ok(Some(named))
        } else {
            Err(format!(
                "{LAUNCHER_VARIABLE} must be the full path of an installed x86sim."
            ))
        };
    }
    let path = environment("PATH").unwrap_or_default();
    Ok(std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("x86sim"))
        .find(|program| runs(program)))
}

fn announce(json: bool, socket: &Path, launcher: Option<&Path>) {
    if json {
        println!(
            "{}",
            json!({"event": "ready", "socket": socket, "x86sim": launcher})
        );
        return;
    }
    println!("Agents:     {}", socket.display());
    match launcher {
        Some(program) => println!("Simulators: {}", program.display()),
        None => println!(
            "Simulators: none. Install x86sim, or name it in {LAUNCHER_VARIABLE}, and start again."
        ),
    }
}

/// Returns once this process is no longer the child of `supervisor`; never without one.
async fn gone(supervisor: Option<libc::pid_t>) {
    let Some(supervisor) = supervisor else {
        return std::future::pending().await;
    };
    loop {
        // SAFETY: getppid has no preconditions and cannot fail.
        if unsafe { libc::getppid() } != supervisor {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
