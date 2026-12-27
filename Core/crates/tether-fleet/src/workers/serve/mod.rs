//! `tether-fleet worker serve`: one disposable device for one lease, on a machine that is
//! not a Mac. It is to `tether-fleet worker run` what `tether serve` is on a Mac: the same
//! arguments, the same JSON events, the same pool folders and baselines, and the same rules for a
//! drain, a release, a crash and a lost hub. It opens no local socket and no page; agents reach
//! the device through the hub alone.
mod actions;
mod adb;
mod approvals;
mod events;
mod hold;
mod life;
mod options;
mod screens;
mod signals;
mod slot;
mod x86sim;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tether_android_host::container::{ContainerHost, ContainerOptions};
use tether_android_host::emulator::StartOptions;
use tether_android_host::world::Recovery;
use tether_android_host::{AndroidHost, HostError, HostOptions};
use tether_fleet_client::session::exit;
use tether_fleet_client::worker::{Held, Platform, hold as hold_baseline};
use tether_hub_link::UpdateOptions;
use tether_hub_link::service_headers::{HUB_VARIABLE, HeaderFile};
use tether_update::supervised::Post;

use super::child::{MACHINE_VARIABLE, PAST_VARIABLE, TOKEN_VARIABLE};
use super::recover::{EMULATORS, SEED, SIMULATORS};
use super::{host, store};
use events::Output;
use life::{Machine, Provider, Worker};
use options::{Options, Source};

/// The emulator host's folder inside the worker's state. Short: the adb socket in it has a path
/// limit.
pub const WORLD: &str = "FleetWorld";
/// Set by a program that starts the worker and stays its parent, to its own process ID.
const SUPERVISOR_VARIABLE: &str = "TETHER_SUPERVISOR_PID";
/// Tokens of other parts of Tether. The worker has no use for them, and its emulator must not
/// inherit them.
const OTHER_TOKENS: [&str; 3] = [
    "TETHER_HUB_API_TOKEN",
    "TETHER_HUB_RUN_TOKEN",
    "TETHER_AUTH_TOKEN",
];
/// Why an agent never gets adb on a container.
pub const NO_ADB: &str = "adb is not offered on Android in a container: its shell would run on this \
     machine's own kernel. Take adb out of limits.offer, or use an emulator.";
/// Together shorter than the time a hub gives a start.
const EMULATOR_START: Duration = Duration::from_secs(60);
const ANDROID_START: Duration = Duration::from_secs(240);

/// What came through the environment.
struct Given {
    token: Option<String>,
    past: Option<String>,
    supervisor: Option<i32>,
    /// The folder it shares with its supervisor for updates of the machine.
    updates: Option<Post>,
}

impl Given {
    /// Reads the variables and removes them, so nothing this process starts can see them. Only
    /// before any thread runs.
    fn take() -> Self {
        let read = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let given = Self {
            token: read(TOKEN_VARIABLE),
            past: read(PAST_VARIABLE),
            supervisor: read(SUPERVISOR_VARIABLE)
                .and_then(|pid| pid.parse().ok())
                .filter(|pid| *pid > 1),
            updates: Post::of_this_worker(),
        };
        let ours = [
            TOKEN_VARIABLE,
            PAST_VARIABLE,
            SUPERVISOR_VARIABLE,
            MACHINE_VARIABLE,
        ];
        for name in ours.into_iter().chain(OTHER_TOKENS) {
            // SAFETY: the program has not started a thread yet, so nobody reads the environment.
            unsafe { std::env::remove_var(name) };
        }
        given
    }
}

/// Whether a worker takes the arguments of [`super::child::arguments`], for `worker check`.
pub fn accepts(args: &[String]) -> Result<(), String> {
    Options::parse(args.get(2..).unwrap_or_default()).map(|_| ())
}

/// Runs the command with the arguments after `worker serve`.
pub fn run(args: &[String]) -> Result<i32, String> {
    let json = args.iter().any(|arg| arg == "--json");
    let options = match Options::parse(args) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{}", options::help());
            return Ok(exit::OK);
        }
        Err(problem) => {
            Output::new(json).emit("error", &problem, &[]);
            return Ok(exit::USAGE);
        }
    };
    let given = Given::take();
    let output = Output::new(options.json);
    let runtime = tokio::runtime::Runtime::new()
        .map_err(|_| "Cannot start the worker's threads.".to_string())?;
    let result = runtime.block_on(serve(options, given, output.clone()));
    runtime.shutdown_timeout(Duration::from_secs(5));
    Ok(match result {
        Ok(()) => exit::OK,
        Err(problem) => {
            output.emit("error", &problem, &[]);
            exit::FAILED
        }
    })
}

/// The worker's own folder, locked for as long as it runs. It must hold nothing of a Mac's
/// worker: that one's devices are not this program's to judge.
fn take_state(state: &Path) -> Result<store::DirLock, String> {
    store::ensure_dir(state)?;
    let lock = store::DirLock::try_take(state)?
        .ok_or("Cannot lock the worker state directory. Use a separate directory per worker.")?;
    check_simulator_record(state)?;
    for other in [SIMULATORS, EMULATORS, SEED] {
        if std::fs::symlink_metadata(state.join(other)).is_ok() {
            return Err(format!(
                "Cannot exclude existing {other} state. Use a separate worker directory."
            ));
        }
    }
    Ok(lock)
}

/// An external simulator is outside the Android and CoreSimulator storage that recovery knows.
pub(super) fn check_simulator_record(state: &Path) -> Result<(), String> {
    if !matches!(state.join(x86sim::RECORD).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        return Err("A simulator may still exist. Inspect the private X86SimDevice record and its pool slot before reuse.".into());
    }
    Ok(())
}

fn android_baseline(pool: &Path, selection: &str) -> Result<Held, String> {
    let held = hold_baseline(pool, selection)?;
    match held.baseline.platform() {
        Platform::Android => Ok(held),
        Platform::Ios => Err(format!(
            "The baseline {} is for iOS simulators, which need a Mac. This worker serves Android \
             emulators.",
            held.baseline.id()
        )),
    }
}

async fn serve(options: Options, given: Given, output: Arc<Output>) -> Result<(), String> {
    let stops = signals::listen(given.supervisor)?;
    let token = given.token.ok_or_else(|| {
        format!("Set {TOKEN_VARIABLE} to the host token tether-hub host add printed.")
    })?;
    let headers = HeaderFile::from_variable(HUB_VARIABLE)?;
    let _state = take_state(&options.state).inspect_err(|_| {
        output.refused_root(&options.state);
    })?;
    let source = match &options.source {
        Source::X86Sim(config) => {
            if !matches!(options.state.join(WORLD).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                return Err("Use a separate state directory for an external simulator.".into());
            }
            Source::X86Sim(config.clone())
        }
        Source::Android(selection) => {
            let held = android_baseline(&options.pool, selection).inspect_err(|_| {
                output.refused_root(&options.pool);
            })?;
            if options.adb && held.baseline.container().is_some() {
                return Err(NO_ADB.into());
            }
            Source::Android(Arc::new(held))
        }
    };
    output.emit(
        "supervision",
        "Accepts release requests from a worker supervisor.",
        &[("version", "1")],
    );
    if let Some(past) = &given.past {
        output.past(past);
    }
    if slot::draining(&options.pool)? {
        output.emit(
            "worker_drained",
            "Fleet worker pool is draining. No new guest will start.",
            &[],
        );
    } else if !stops.requested() {
        let state = options.state.clone();
        life::forget_files(&state)?;
        let provider = match source {
            Source::X86Sim(config) => {
                Provider::X86Sim(Arc::new(x86sim::Simulator::new(config, &state)?))
            }
            Source::Android(held) => Provider::Android {
                machine: open_machine(&state, held.baseline.container(), &output).await?,
                held,
            },
        };
        let outcome = life::live(Worker {
            options,
            token,
            provider: provider.clone(),
            output: output.clone(),
            stops,
            read: Arc::new({
                let state = state.clone();
                move || host::read(&state)
            }),
            headers,
            updates: given.updates.and_then(UpdateOptions::of_a_worker),
            #[cfg(test)]
            linked: None,
        })
        .await;
        // Also after a refusal that came before there was a device: the adb server runs.
        if let Provider::Android { machine: host, .. } = provider {
            let closed = host.retire().await;
            if closed.is_ok() && host.is_empty() {
                // The keys, tokens and logs of this device. A folder that cannot be removed holds no
                // device any more, and the next worker opens it again.
                if let Err(error) = remove_used_folder(&state.join(WORLD), HELPERS_END).await {
                    eprintln!(
                        "warning: The files of the last device could not be deleted: {error}"
                    );
                }
            }
            outcome?;
            closed?;
        } else {
            outcome?;
        }
    }
    output.emit("stopped", "The worker stopped.", &[]);
    Ok(())
}

/// How long the helpers that Google's emulator program starts may outlive the emulator: its own
/// watchdog waits 20 seconds.
const HELPERS_END: Duration = Duration::from_secs(25);

/// Deletes `folder`, again for up to `limit` while a program that is about to end still writes
/// there: a file made during the deletion makes it fail.
async fn remove_used_folder(folder: &Path, limit: Duration) -> std::io::Result<()> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        match std::fs::remove_dir_all(folder) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !folder.exists() => {
                return Ok(());
            }
            Err(error) if tokio::time::Instant::now() >= deadline => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

/// The sentence that ends the worker, after the typed line when a device folder is not private.
fn cannot_open(error: &HostError, output: &Output) -> String {
    if matches!(error, HostError::NotPrivate(_)) {
        output.refused_sandbox();
    }
    error.to_string()
}

/// The host of the one device: a container for `image`, or else an emulator.
async fn open_machine(
    state: &Path,
    image: Option<&str>,
    output: &Output,
) -> Result<Arc<dyn Machine>, String> {
    let Some(image) = image else {
        return Ok(Arc::new(open_host(state, output).await?));
    };
    let host = ContainerHost::open(ContainerOptions {
        root: state.join(WORLD),
        image: image.to_owned(),
        agent_dex: None,
        test_names: test_names(),
        start: start_options(),
    })
    .await
    .map_err(|error| cannot_open(&error, output))?;
    if let Err(problem) = nothing_kept(host.recovery()) {
        let _ = host.shut_down().await;
        return Err(problem);
    }
    Ok(Arc::new(host))
}

fn start_options() -> StartOptions {
    StartOptions {
        console_timeout: EMULATOR_START,
        boot_timeout: ANDROID_START,
        ..StartOptions::default()
    }
}

/// Debug builds only: a check on a machine with other people's emulators names its own so that
/// they can be told apart.
fn test_names() -> bool {
    cfg!(debug_assertions) && std::env::var_os("TETHER_FLEET_TEST_NAMES").is_some()
}

fn nothing_kept(recovery: &Recovery) -> Result<(), String> {
    if recovery.kept.is_empty() {
        return Ok(());
    }
    Err(
        "The device of an earlier worker is still in this worker's folder and could not be \
         removed. Run tether-fleet worker recover before restarting."
            .into(),
    )
}

async fn open_host(state: &Path, output: &Output) -> Result<AndroidHost, String> {
    let mut options = HostOptions::new(state.join(WORLD));
    options.start = start_options();
    options.test_names = test_names();
    let host = AndroidHost::open(options)
        .await
        .map_err(|error| cannot_open(&error, output))?;
    if let Err(problem) = nothing_kept(host.recovery()) {
        let _ = host.shut_down().await;
        return Err(problem);
    }
    Ok(host)
}

#[cfg(test)]
mod tests;
