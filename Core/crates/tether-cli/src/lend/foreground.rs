//! `tether lend --foreground`: the hub made here and the workers in this terminal, without a
//! service. The hub runs in this process and the workers' supervisor beside it. Control-C lets
//! held devices finish, then stops the hub.

use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use tether_hub::command::{Settings, StopSignals, start};
use tokio::signal::unix::{SignalKind, signal};

const POLL: Duration = Duration::from_millis(250);

/// The hub of this terminal.
struct Hub {
    stop: tokio::sync::oneshot::Sender<()>,
    thread: JoinHandle<()>,
}

impl Hub {
    /// Starts the hub of `folder` with the settings of its file alone: a variable of this shell
    /// must not open it to a network.
    fn start(folder: &Path) -> Result<Self, String> {
        let settings = Settings::for_folder(folder);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (up, started) = channel();
        let thread = std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = up.send(Err(error.to_string()));
                    return;
                }
            };
            runtime.block_on(async {
                match start(&settings, std::env::current_exe().ok().as_deref()).await {
                    Ok(hub) => {
                        let _ = up.send(Ok(()));
                        let _ = stopped.await;
                        hub.shutdown().await;
                    }
                    Err(error) => {
                        let _ = up.send(Err(error));
                    }
                }
            });
        });
        started
            .recv()
            .unwrap_or_else(|_| Err("The hub ended while it started.".into()))?;
        Ok(Self { stop, thread })
    }

    fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.thread.join();
    }
}

/// What runs in this terminal.
pub struct Running {
    hub: Option<Hub>,
    workers: Child,
    stops: Receiver<()>,
}

/// Starts the hub of `hub`, when it has to run here, and the workers of `file`.
pub fn run(hub: Option<&Path>, program: &Path, file: &Path) -> Result<Running, String> {
    let stops = stops()?;
    let hub = hub.map(Hub::start).transpose()?;
    // Its lines go where messages go: standard output is this command's own answer.
    let messages = (std::io::stderr().as_fd().try_clone_to_owned())
        .map_or_else(|_| Stdio::null(), Stdio::from);
    let workers = Command::new(program)
        .args(["worker", "run"])
        .arg(file)
        .env_remove("TETHER_HUB_TOKEN")
        .env_remove("TETHER_HUB_ADMIN_EMAIL")
        .env_remove("TETHER_HUB_ADMIN_PASSWORD")
        .stdin(Stdio::null())
        .stdout(messages)
        // Control-C reaches this command alone, which then lets the workers finish.
        .process_group(0)
        .spawn();
    match workers {
        Ok(workers) => Ok(Running {
            hub,
            workers,
            stops,
        }),
        Err(error) => {
            if let Some(hub) = hub {
                hub.stop();
            }
            Err(format!("Could not start {}: {error}", program.display()))
        }
    }
}

/// A message for each Control-C and SIGTERM, and when the terminal is closed.
fn stops() -> Result<Receiver<()>, String> {
    let (send, stops) = channel();
    let (up, started) = channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let runtime = match runtime {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = up.send(Err(error.to_string()));
                return;
            }
        };
        runtime.block_on(async {
            let signals =
                StopSignals::new().and_then(|stop| Ok((stop, signal(SignalKind::hangup())?)));
            match signals {
                Ok((mut signals, mut hangup)) => {
                    let _ = up.send(Ok(()));
                    loop {
                        tokio::select! {
                            () = signals.recv() => {}
                            _ = hangup.recv() => {}
                        }
                        if send.send(()).is_err() {
                            return;
                        }
                    }
                }
                Err(error) => {
                    let _ = up.send(Err(error.to_string()));
                }
            }
        });
    });
    started
        .recv()
        .unwrap_or_else(|_| Err("Could not listen for Control-C.".into()))?;
    Ok(stops)
}

impl Running {
    /// An error once somebody pressed Control-C or the workers ended by themselves.
    pub fn goes_on(&mut self) -> Result<(), String> {
        if let Ok(Some(status)) = self.workers.try_wait() {
            return Err(format!("The workers ended by themselves ({status})."));
        }
        if self.stops.try_recv().is_ok() {
            return Err("Stopped before it was ready.".into());
        }
        Ok(())
    }

    /// Waits until somebody stops it, then lets everything finish. Returns whether the workers
    /// ended cleanly; an error when they ended by themselves.
    pub fn wait(mut self, say: &dyn Fn(&str)) -> Result<bool, String> {
        loop {
            if self.stops.try_recv().is_ok() {
                return Ok(self.stop(say));
            }
            if let Err(error) = self.goes_on() {
                self.stop(say);
                return Err(error);
            }
            std::thread::sleep(POLL);
        }
    }

    /// Lets held devices finish, then stops the workers and, last, the hub: the workers tell it
    /// that they leave.
    pub fn stop(mut self, say: &dyn Fn(&str)) -> bool {
        if let Ok(None) = self.workers.try_wait() {
            say("Stopping. Held devices get up to 10 minutes…");
            // SAFETY: the child has not been waited for, so the number is still its own.
            unsafe {
                libc::kill(self.workers.id() as libc::pid_t, libc::SIGTERM);
            }
        }
        let clean = loop {
            match self.workers.try_wait() {
                Ok(Some(status)) => break status.success(),
                Err(_) => break false,
                Ok(None) => std::thread::sleep(POLL),
            }
            if self.stops.try_recv().is_ok() {
                say("Still waiting for held devices to come back. tether return gives one back.");
            }
        };
        if let Some(hub) = self.hub {
            hub.stop();
        }
        clean
    }
}
