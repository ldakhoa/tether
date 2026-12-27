//! The processes of an update. The guardian, in a session of its own, holds the lock and starts
//! the worker; when the worker dies, it starts the next one, which goes on where `state.json`
//! says. Both are `tether update` with an internal word, and both are given the lock as their
//! standard input, so it lasts for as long as either of them lives.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use tether_components::Cancel;
use tether_components::run::{Patience, query};

use crate::command::BY_HUB;
use crate::package::KEPT;
use crate::state::{Folder, Lock, State};
use crate::worker::{Ask, Failure, Machine, Next};
use crate::{Reason, Request};

/// The words after `update` that start the two processes.
pub const GUARDIAN: &str = "--guardian";
pub const WORKER: &str = "--worker";
/// How often the guardian starts a worker for one update. Two are planned: the one that makes
/// the copy, and the one that runs from it.
const WORKERS: u32 = 8;
/// How long a new update waits for the lock, which a look at the state takes for a moment.
const LOCK_WITHIN: Duration = Duration::from_secs(3);
const ANSWER_BYTES: usize = 4 << 10;

/// What began.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    /// The update that was asked for.
    New(String),
    /// One that was interrupted earlier and has to end first.
    Resumed(String),
}

impl Started {
    pub fn id(&self) -> &str {
        match self {
            Self::New(id) | Self::Resumed(id) => id,
        }
    }
}

/// An id for an update a person starts.
pub fn new_id() -> String {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}-{:x}", since.as_micros(), std::process::id())
}

fn take_lock(machine: &Machine) -> Result<Lock, Failure> {
    const POLL: Duration = Duration::from_millis(100);
    let unusable = |why| (Reason::StateUnusable, Some(why));
    machine.folder.open().map_err(unusable)?;
    let mut waited = Duration::ZERO;
    loop {
        if let Some(lock) = machine.folder.lock().map_err(unusable)? {
            return Ok(lock);
        }
        if waited >= LOCK_WITHIN {
            return Err((Reason::Busy, None));
        }
        machine.context.system.sleep(POLL);
        waited += POLL;
    }
}

/// Accepts an update, or goes on with one that was interrupted, and has `spawn` start the
/// guardian with the lock. `program` is the running `tether`.
pub fn start(
    machine: &Machine,
    program: &Path,
    ask: &Ask,
    spawn: &dyn Fn(&Path, &File) -> io::Result<()>,
) -> Result<Started, Failure> {
    let lock = take_lock(machine)?;
    // What an earlier version left and this one cannot read says nothing about the services,
    // which the plan looks at itself.
    let before = machine.folder.state().ok().flatten();
    let (started, state) = match before.filter(|state| !state.finished()) {
        Some(state) => (Started::Resumed(state.progress.id.clone()), state),
        None => {
            let id = ask.by_hub.clone().unwrap_or_else(new_id);
            let state = machine.plan(program, ask, id)?;
            machine
                .folder
                .write_state(&state)
                .map_err(|why| (Reason::StateUnusable, Some(why)))?;
            (Started::New(state.progress.id.clone()), state)
        }
    };
    spawn(program, &lock.0).map_err(|error| {
        // Nobody will work on it: it must not look as if it were interrupted.
        if matches!(started, Started::New(_)) {
            let mut state = state;
            state.failed(Reason::Interrupted, None);
            state.finish(crate::Outcome::Failed);
            let _ = machine.folder.write_state(&state);
        }
        (
            Reason::StateUnusable,
            Some(format!("Could not start the updater: {error}")),
        )
    })?;
    Ok(started)
}

/// `tether update` with an internal word and the lock.
fn command(program: &Path, word: &str, lock: &File) -> io::Result<Command> {
    let mut command = Command::new(program);
    command
        .args(["update", word])
        .stdin(Stdio::from(lock.as_fd().try_clone_to_owned()?))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

/// Starts the guardian apart from this process, its terminal and its service.
pub fn spawn_guardian(program: &Path, lock: &File) -> io::Result<()> {
    let mut command = command(program, GUARDIAN, lock)?;
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    // Only collects its exit status, should this process live that long.
    let _ = std::thread::Builder::new()
        .name("update-guardian".into())
        .spawn(move || child.wait());
    Ok(())
}

/// Has `program`, the `tether` beside the one that serves this Mac, start what a hub asked for.
/// The update then goes on apart from this process, which it restarts.
pub fn pass_on(program: &Path, request: &Request) -> Result<(), Reason> {
    /// What the program may see: also which build it belongs to, and the folders of a Linux
    /// user, as in the service this process runs in.
    const SEEN: &[&str] = &[
        "PATH",
        "LANG",
        "TETHER_BUNDLE_ID",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
    ];
    let version = request.version.to_string();
    let mut command = Command::new(program);
    command
        .args(["update", "--version", &version, BY_HUB, &request.id])
        .args(request.now.then_some("--now"))
        .env_clear()
        .envs(
            KEPT.iter()
                .chain(SEEN)
                .filter_map(|name| Some((*name, std::env::var_os(name)?))),
        );
    let cancel = Cancel::default();
    let answer = query(
        Some(command),
        ANSWER_BYTES,
        &Patience::new(&cancel, Duration::ZERO),
    )
    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    .unwrap_or_default();
    if answer["started"] == request.id {
        return Ok(());
    }
    Err(serde_json::from_value(answer["refused"].clone()).unwrap_or(Reason::StateUnusable))
}

/// The program the next worker runs: the copy once there is one, because the installation
/// replaces the package's own.
fn next_program(state: &State, own: &Path) -> PathBuf {
    state
        .copy
        .as_ref()
        .map(|copy| copy.join("bin").join(state.package.updater()))
        .filter(|program| program.is_file())
        .unwrap_or_else(|| own.to_path_buf())
}

/// Starts workers until the update is finished. `run` starts one and waits for its end. When
/// none gets it done, `last` has the services go back.
pub fn guard(
    folder: &Folder,
    own: &Path,
    run: &dyn Fn(&Path) -> io::Result<()>,
    last: &dyn Fn(&mut State),
) {
    for _ in 0..WORKERS {
        let Ok(Some(state)) = folder.state() else {
            return;
        };
        if state.finished() {
            return;
        }
        let program = next_program(&state, own);
        if run(&program).is_err() && program != own {
            let _ = run(own);
        }
    }
    if let Ok(Some(mut state)) = folder.state()
        && !state.finished()
    {
        last(&mut state);
        let _ = folder.write_state(&state);
    }
}

/// The guardian process: `given` is its standard input.
pub fn run_guardian(machine: &Machine, own: &Path, given: File) -> bool {
    let Some(lock) = machine.folder.given(given) else {
        return false;
    };
    let run = |program: &Path| {
        command(program, WORKER, &lock.0)?.spawn()?.wait()?;
        Ok(())
    };
    guard(machine.folder, own, &run, &|state| {
        machine.last_resort(state)
    });
    true
}

/// The worker process.
pub fn run_worker(machine: &Machine, given: File) -> bool {
    let Some(_lock) = machine.folder.given(given) else {
        return false;
    };
    let Ok(Some(mut state)) = machine.folder.state() else {
        return false;
    };
    matches!(machine.run(&mut state), Next::Finished | Next::FromCopy)
}
