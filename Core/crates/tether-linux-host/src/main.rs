//! The standalone host on Linux. `tether serve` runs it, and `tether-mcp` starts it when an agent
//! connects. It serves the same tools over the same socket as the host on a Mac, for the iOS
//! simulators of an optional x86sim launcher and private Android emulators.
mod android;
mod approvals;
mod options;
mod web;

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tether_core::device::{DeviceBackend, DeviceRegistry};
use tether_core::host::NoObserver;
use tether_core::review::ReviewStore;
use tether_core::server::AgentServer;
use tether_core::tools::ToolHost;
use tether_mcp::AppIdentity;
use tether_x86sim::LocalSimulators;
use tokio::signal::unix::{SignalKind, signal};

use approvals::Approvals;
use options::Options;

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

    if options.check_android {
        android::check_installation(&state, &options.slots)?;
        println!("Android SDK, x86-64 image and KVM available.");
        return Ok(());
    }
    // Before anything is written, so that a signal cannot leave the socket or the folder behind.
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|error| error.to_string())?;
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;

    private_folder(&state)?;
    let scratch = tempfile::Builder::new()
        .prefix("x86sim-")
        .tempdir_in(&state)
        .map_err(|error| format!("Cannot create a folder for screenshots: {error}"))?;

    let launcher = if options.android_only {
        None
    } else {
        find_launcher(environment)?
    };
    let instances = android::prepare(&state, &options.slots).await?;
    let mut backends: Vec<Arc<dyn DeviceBackend>> = launcher
        .iter()
        .map(|program| {
            Arc::new(LocalSimulators::new(
                program.clone(),
                scratch.path().to_owned(),
            )) as Arc<dyn DeviceBackend>
        })
        .collect();
    backends.extend(
        instances
            .iter()
            .map(|instance| instance.host.clone() as Arc<dyn DeviceBackend>),
    );
    let mut host = ToolHost::new(
        DeviceRegistry::new(backends),
        Arc::new(Approvals {
            allowed: options.allow,
        }),
        Arc::new(NoObserver),
    );
    configure_storage(&mut host, &identity, &home);
    host.headless = true;
    let control = Arc::new(web::Control::default());
    if options.web_port.is_some() {
        host.holds = Some(control.clone());
    }
    let server = AgentServer::starting(host, socket, env!("CARGO_PKG_VERSION"));
    if let Err(error) = server.start().await {
        android::stop(&instances).await?;
        return Err(error.to_string());
    }
    let page = if let Some(port) = options.web_port {
        match web::start(
            port,
            scratch.path(),
            &instances,
            server.host().clone(),
            control,
            options.json,
        )
        .await
        {
            Ok(page) => Some(page),
            Err(reason) => {
                server.stop().await;
                android::stop(&instances).await?;
                return Err(reason);
            }
        }
    } else {
        None
    };
    announce(options.json, server.socket_path(), launcher.as_deref());

    let _boots = android::boot(&instances, options.json);
    let supervisor = environment(SUPERVISOR_VARIABLE).and_then(|text| text.parse().ok());
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
        () = gone(supervisor) => {}
    }
    drop(page);
    server.stop().await;
    android::stop(&instances).await
}

// Reviews include screens. Keep their history and cached files in the same build
// as the socket even when a caller supplies a custom slot state directory.
fn configure_storage(host: &mut ToolHost, identity: &AppIdentity, home: &Path) {
    host.paths.caches = identity.caches_folder(home);
    host.reviews = ReviewStore::shared(identity.reviews_folder(home));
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
        None => println!("iOS simulators: none."),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_build_owns_its_review_and_cache_folders() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let release = AppIdentity::release();
        let debug = AppIdentity::resolving(Some("dev.tether.Tether.debug"));
        let build = |identity: &AppIdentity| {
            let mut host = ToolHost::new(
                DeviceRegistry::new(Vec::new()),
                Arc::new(Approvals {
                    allowed: Default::default(),
                }),
                Arc::new(NoObserver),
            );
            configure_storage(&mut host, identity, home);
            assert_eq!(host.reviews.root(), identity.reviews_folder(home));
            assert_eq!(host.paths.caches, identity.caches_folder(home));
            host
        };
        let first = build(&debug);
        let second = build(&release);
        assert_ne!(first.reviews.root(), second.reviews.root());
        assert_ne!(first.paths.caches, second.paths.caches);
    }
}
