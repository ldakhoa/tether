//! One emulator the worker starts for a lease and stops after it.
//!
//! The marker is on disk before the process exists, the process runs with the private world as
//! its HOME and its temporary folder, and the worker signals it only through its own child handle
//! (a later worker's recovery only when the marker proves the process). The heartbeat starts with
//! the process: the emulator stops by itself two minutes after the last gRPC call
//! (`-idle-grpc-timeout`, counted from its start), so a worker killed outright leaves nothing
//! running for long, even before the next worker's recovery.
//! Before the worker sends the emulator anything, it proves the ports: the announcement names
//! the reserved ports and a token, no window, and the process itself listens on all three.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::HostError;
use crate::adb::{Adb, private_environment};
use crate::avd::{Avd, AvdSpec};
use crate::check::{self, CheckLine};
use crate::console::Console;
use crate::grpc::Grpc;
use crate::isolation::{self, Isolation};
use crate::ports::Reservation;
use crate::process::ProcessIdentity;
use crate::sdk::Sdk;
use crate::world::{Announcement, Marker, MarkerKind, World, log_tail, read_announcements};

/// Why a start ends early.
pub const RETIRING: &str = "The host is shutting down.";

/// How long the emulator may go without a gRPC call before it stops by itself.
pub const IDLE_SECONDS: u32 = 120;

/// Limits of a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartOptions {
    /// How long the emulator may take to announce itself and open its ports.
    pub console_timeout: Duration,
    /// How long Android may take to finish booting and draw its screen.
    pub boot_timeout: Duration,
    /// How often the heartbeat calls the emulator.
    pub heartbeat: Duration,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            console_timeout: Duration::from_secs(120),
            boot_timeout: Duration::from_secs(300),
            heartbeat: Duration::from_secs(u64::from(IDLE_SECONDS / 4)),
        }
    }
}

/// A running emulator of the worker's. Dropping it without [`Emulator::stop`] ends the
/// heartbeat and kills the process; the marker and the files stay for the next recovery.
#[derive(Debug)]
pub struct Emulator {
    pub avd_name: String,
    ports: Reservation,
    /// The process as this worker's own child. Until the worker has taken its exit status, its
    /// id belongs to it, so a signal through this handle needs no other proof.
    child: Child,
    /// The child's id, kept for after it ended.
    pid: i32,
    marker: Marker,
    log: PathBuf,
    discovery: Vec<PathBuf>,
    heartbeat: Option<JoinHandle<()>>,
    /// Keeps the guest closed, from [`Emulator::isolate`] on.
    guard: Option<JoinHandle<()>>,
    isolation: Isolation,
    stopped: bool,
}

impl Emulator {
    /// The adb serial the worker's adb server gives it.
    pub fn serial(&self) -> String {
        format!("emulator-{}", self.ports.console)
    }

    pub fn console_port(&self) -> u16 {
        self.ports.console
    }

    pub fn adb_port(&self) -> u16 {
        self.ports.adb()
    }

    pub fn grpc_port(&self) -> u16 {
        self.ports.grpc
    }

    pub fn pid(&self) -> Option<i32> {
        self.child.id().map(|pid| pid as i32)
    }

    /// Writes the marker, starts the emulator with no window, sound or saved state on the
    /// reserved ports, and starts the heartbeat.
    pub async fn launch(
        world: &World,
        sdk: &Sdk,
        avd: &Avd,
        spec: &AvdSpec,
        ports: Reservation,
        options: &StartOptions,
    ) -> Result<Self, HostError> {
        let (output, log) = world.new_log("emulator")?;
        let errors = output.try_clone()?;
        let mut marker = Marker::new(
            MarkerKind::Emulator,
            avd.name.clone(),
            &sdk.emulator_folder(),
        );
        world.write_marker(&marker)?;
        let isolation = Isolation::of(spec.block_network);
        let mut command = if cfg!(target_os = "macos") {
            let (program, before) = isolation::sandboxed(&sdk.emulator(), &[ports.modem]);
            let mut command = Command::new(program);
            command
                .args(before)
                .args(["-modem-simulator-port", &ports.modem.to_string()]);
            command
        } else {
            Command::new(sdk.emulator())
        };
        command
            .args(arguments(&avd.name, ports.console, ports.grpc, spec))
            .env_clear()
            // Its announcement to an adb server goes to a port where none can listen: the
            // worker registers it with its own server once the ports are proven.
            .envs(private_environment(world))
            .env("ANDROID_SDK_ROOT", &sdk.root)
            .env("ANDROID_HOME", &sdk.root)
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors)
            // Its own process group: a Ctrl-C meant for the worker reaches the worker, which
            // then stops the emulator properly.
            .process_group(0)
            .kill_on_drop(false);
        // Leave time for Android and its video encoder on a small software-rendering host.
        if spec.gpu.emulator_value() == "lavapipe"
            && std::thread::available_parallelism().is_ok_and(|n| n.get() == 4)
        {
            command.env("LP_NUM_THREADS", "2");
        }
        without_core_dumps(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = world.remove_marker(&marker);
                return Err(HostError::Setup(format!(
                    "Could not start the emulator: {error}"
                )));
            }
        };
        let pid = child.id().map(|pid| pid as i32).unwrap_or(0);
        if let Some(identity) = started(pid, &marker).await {
            marker.process = Some(identity);
            if let Err(error) = world.write_marker(&marker) {
                // The first marker still names it, but nothing would stop it before the next
                // recovery: stop it now.
                let _ = child.start_kill();
                let _ = timeout(Duration::from_secs(10), child.wait()).await;
                if let Ok(Some(_)) = child.try_wait() {
                    let _ = world.remove_marker(&marker);
                }
                return Err(error);
            }
        }
        let mut emulator = Self {
            avd_name: avd.name.clone(),
            ports,
            child,
            pid,
            marker,
            log,
            discovery: world.discovery_folders(),
            heartbeat: None,
            guard: None,
            isolation,
            stopped: false,
        };
        emulator.start_heartbeat(options.heartbeat);
        Ok(emulator)
    }

    /// The process now, when the marker still proves it is the emulator this value started.
    pub fn verify(&self) -> Result<ProcessIdentity, HostError> {
        self.pid()
            .and_then(ProcessIdentity::of)
            .filter(|process| self.marker.proves(process))
            .ok_or_else(|| {
                HostError::Setup("The emulator the worker started is no longer running.".into())
            })
    }

    /// What this emulator process wrote about itself in the private temporary folder.
    pub fn announcement(&self) -> Option<Announcement> {
        let pid = self.pid()?;
        read_announcements(&self.discovery)
            .into_iter()
            .find(|announcement| {
                announcement.pid == pid && announcement.avd_name.as_deref() == Some(&self.avd_name)
            })
    }

    /// Proves that the ports belong to this process: its announcement names the reserved
    /// ports, a gRPC token and no window, and the process listens on all three ports. Returns
    /// the announcement.
    pub async fn prove(&self) -> Result<Announcement, HostError> {
        let process = self.verify()?;
        let announcement = self
            .announcement()
            .ok_or_else(|| HostError::Setup("The emulator has not announced itself yet.".into()))?;
        let listening = tokio::task::spawn_blocking(move || process.listening_ports())
            .await
            .map_err(|error| HostError::Setup(error.to_string()))?
            .unwrap_or_default();
        check_ports(&announcement, &self.ports.all(), &listening)?;
        Ok(announcement)
    }

    /// The token that guards gRPC, from the proven announcement.
    pub async fn grpc_token(&self) -> Result<String, HostError> {
        self.prove()
            .await?
            .grpc_token
            .ok_or_else(|| HostError::Setup("The emulator announced no gRPC token.".into()))
    }

    /// Whether the process has ended.
    pub fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    fn exited(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(stopped_while_starting(
                &status.to_string(),
                &check::acceleration_line(Path::new("/dev/kvm"), None),
                &log_tail(&self.log),
            )),
            _ => None,
        }
    }

    /// Waits until the emulator has announced itself and proven its ports, registers it with
    /// the worker's adb server, and waits until Android says it finished booting, its home screen
    /// is in front and the screen shows something.
    pub async fn wait_for_boot(
        &mut self,
        adb: &Adb,
        options: &StartOptions,
        retiring: &std::sync::atomic::AtomicBool,
    ) -> Result<(), HostError> {
        let given_up = || retiring.load(std::sync::atomic::Ordering::Acquire);
        let started = Instant::now();
        let ports_deadline = started + options.console_timeout;
        let mut last_refusal;
        loop {
            if let Some(message) = self.exited() {
                return Err(HostError::Setup(message));
            }
            if given_up() {
                return Err(HostError::Setup(RETIRING.into()));
            }
            match self.prove().await {
                Ok(_) => break,
                Err(error) => last_refusal = error.to_string(),
            }
            if Instant::now() >= ports_deadline {
                return Err(HostError::Setup(format!(
                    "The emulator did not prove its ports in time: {last_refusal} Its log ends: {}",
                    log_tail(&self.log)
                )));
            }
            sleep(Duration::from_millis(500)).await;
        }
        let deadline = started + options.boot_timeout;
        let serial = self.serial();
        let mut missing = "adb does not list it";
        loop {
            if let Some(message) = self.exited() {
                return Err(HostError::Setup(message));
            }
            if Instant::now() >= deadline {
                return Err(HostError::TimedOut(format!(
                    "the Android emulator to start: {missing}"
                )));
            }
            if given_up() {
                return Err(HostError::Setup(RETIRING.into()));
            }
            let devices = adb.devices().await.unwrap_or_default();
            match devices.iter().find(|(name, _)| *name == serial) {
                None => {
                    self.verify()?;
                    let _ = adb
                        .host_command(&format!("host:emulator:{}", self.adb_port()))
                        .await;
                }
                Some((_, state)) if state == "device" => {
                    let booted = adb
                        .shell(
                            &serial,
                            "getprop sys.boot_completed",
                            Duration::from_secs(5),
                        )
                        .await
                        .is_ok_and(|output| output.output().trim() == "1");
                    missing = if !booted {
                        "Android has not finished booting"
                    } else if let Err(missing) = home_shows(adb, &serial).await {
                        missing
                    } else if !screen_draws(adb, &serial).await {
                        "its screen shows nothing"
                    } else {
                        break;
                    };
                }
                Some(_) => missing = "adb cannot use it yet",
            }
            sleep(Duration::from_millis(1000)).await;
        }
        self.prove().await?;
        Ok(())
    }

    pub fn isolation(&self) -> Isolation {
        self.isolation
    }

    /// Closes the booted guest to what [`Isolation`] promises, before anyone gets the device, and
    /// looks every `every` whether it still is: Android's network daemon writes its own rules when
    /// it restarts. A guest that will not stay closed is ended, and so is one that stops answering.
    pub async fn isolate(&mut self, adb: &Adb, every: Duration) -> Result<(), HostError> {
        let serial = self.serial();
        isolation::require(adb, &serial, self.isolation).await?;
        let (adb, marker) = (adb.clone(), self.marker.clone());
        let (pid, isolation) = (self.pid, self.isolation);
        self.guard = Some(tokio::spawn(async move {
            let look = || isolation::close(&adb, &serial, isolation);
            let lost = isolation::watch(every, look).await;
            if let Some(process) = ProcessIdentity::of(pid).filter(|process| marker.proves(process))
            {
                eprintln!("warning: {serial} {lost}; stopping it.");
                process.signal(libc::SIGKILL);
            }
        }));
        Ok(())
    }

    fn start_heartbeat(&mut self, every: Duration) {
        let marker = self.marker.clone();
        let pid = self.pid;
        let discovery = self.discovery.clone();
        let name = self.avd_name.clone();
        let port = self.ports.grpc;
        self.heartbeat = Some(tokio::spawn(async move {
            let mut grpc: Option<Grpc> = None;
            loop {
                sleep(every).await;
                // Only the process this worker started gets the heartbeat; another one on the
                // same port is left to expire. A proof that fails once is tried again: giving up
                // would end the emulator two minutes later, in the middle of its lease.
                let Some(process) =
                    ProcessIdentity::of(pid).filter(|process| marker.proves(process))
                else {
                    grpc = None;
                    continue;
                };
                if grpc.is_none() {
                    // Until it has announced itself, the emulator has not started counting.
                    let token = read_announcements(&discovery)
                        .into_iter()
                        .find(|a| a.pid == pid && a.avd_name.as_deref() == Some(&name))
                        .and_then(|announcement| {
                            (announcement.grpc_port == Some(port))
                                .then_some(announcement.grpc_token)
                                .flatten()
                        });
                    let Some(token) = token else { continue };
                    // The token goes only to a port the emulator itself listens on.
                    let listens = tokio::task::spawn_blocking(move || {
                        process
                            .listening_ports()
                            .is_some_and(|ports| ports.contains(&port))
                    })
                    .await
                    .unwrap_or(false);
                    if !listens {
                        continue;
                    }
                    grpc = Some(Grpc::new(port, Some(token)));
                }
                if let Some(client) = &grpc
                    && client.status().await.is_err()
                {
                    // Proven again before the next call.
                    grpc = None;
                }
            }
        }));
    }

    /// Sends `signal` to the child, unless its exit status has been taken.
    fn signal(&self, signal: i32) {
        if let Some(pid) = self.pid().filter(|pid| *pid > 0) {
            // SAFETY: `kill` takes plain integers. The child is unreaped, so its id is its own.
            unsafe { libc::kill(pid, signal) };
        }
    }

    /// Stops the emulator: the console's `kill`, then SIGTERM and SIGKILL to the child. Removes
    /// its announcement and the marker once the process is gone. Fails, and keeps everything for
    /// another attempt, when the process does not end. The caller deletes the virtual device
    /// after a stop that succeeded.
    pub async fn stop(&mut self, world: &World) -> Result<(), HostError> {
        if self.stopped {
            return Ok(());
        }
        for task in [self.heartbeat.take(), self.guard.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            // The console's `kill` lets the emulator end cleanly, and goes only to proven ports.
            let mut asked = false;
            if self.prove().await.is_ok()
                && let Ok(console) = Console::connect(
                    self.ports.console,
                    world.console_token().as_deref(),
                    Duration::from_secs(3),
                )
                .await
            {
                asked = console.command("kill").await.is_ok();
            }
            let grace = if asked {
                Duration::from_secs(15)
            } else {
                Duration::ZERO
            };
            if timeout(grace, self.child.wait()).await.is_err() {
                self.signal(libc::SIGTERM);
                if timeout(Duration::from_secs(20), self.child.wait())
                    .await
                    .is_err()
                {
                    self.signal(libc::SIGKILL);
                    let _ = timeout(Duration::from_secs(10), self.child.wait()).await;
                }
            }
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            return Err(HostError::Setup("The emulator did not stop.".into()));
        }
        for folder in &self.discovery {
            let _ = std::fs::remove_file(folder.join(format!("pid_{}.ini", self.pid)));
        }
        world.remove_marker(&self.marker)?;
        self.stopped = true;
        Ok(())
    }
}

impl Drop for Emulator {
    fn drop(&mut self) {
        for task in [self.heartbeat.take(), self.guard.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        if !self.stopped && matches!(self.child.try_wait(), Ok(None)) {
            self.signal(libc::SIGKILL);
        }
    }
}

/// Keeps the kernel from writing the program's memory to the disk when it crashes. For an emulator
/// that is several gigabytes, with whatever its guest held, and until it is written the dead
/// emulator keeps its ports open and answers nothing.
fn without_core_dumps(command: &mut Command) {
    // Linux hands a dump to a program whatever the limit is, except at 1.
    let bytes = if cfg!(target_os = "linux") { 1 } else { 0 };
    let limit = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    // SAFETY: setrlimit may be called between fork and exec, and `limit` is the closure's own.
    unsafe {
        command.pre_exec(move || match libc::setrlimit(libc::RLIMIT_CORE, &limit) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        });
    }
}

/// The process `marker` describes, once it runs. On macOS the child is the sandbox's program for a
/// moment before it becomes the emulator.
async fn started(pid: i32, marker: &Marker) -> Option<ProcessIdentity> {
    for _ in 0..40 {
        let identity = ProcessIdentity::of(pid)?;
        if marker.proves(&identity) {
            return Some(identity);
        }
        sleep(Duration::from_millis(25)).await;
    }
    None
}

/// Whether `announcement` and `listening` prove the reserved `ports` ([console, adb, gRPC]).
pub fn check_ports(
    announcement: &Announcement,
    ports: &[u16; 3],
    listening: &BTreeSet<u16>,
) -> Result<(), HostError> {
    let [console, adb, grpc] = *ports;
    if announcement.console_port != Some(console)
        || announcement.adb_port != Some(adb)
        || announcement.grpc_port != Some(grpc)
    {
        return Err(HostError::Setup(
            "The emulator announced other ports than the worker reserved.".into(),
        ));
    }
    if announcement.has_window {
        return Err(HostError::Setup("The emulator announced a window.".into()));
    }
    if announcement.grpc_token.is_none() {
        return Err(HostError::Setup(
            "The emulator announced no gRPC token.".into(),
        ));
    }
    if let Some(port) = ports.iter().find(|port| !listening.contains(port)) {
        return Err(HostError::Setup(format!(
            "The emulator process does not listen on port {port} yet."
        )));
    }
    Ok(())
}

/// The emulator's command line.
pub fn arguments(name: &str, console_port: u16, grpc_port: u16, spec: &AvdSpec) -> Vec<String> {
    [
        "-avd",
        name,
        "-no-window",
        "-no-audio",
        "-no-boot-anim",
        "-no-snapshot",
        "-no-metrics",
        "-crash-report-mode",
        "never",
        "-port",
        &console_port.to_string(),
        "-grpc",
        &grpc_port.to_string(),
        "-grpc-use-token",
        "-idle-grpc-timeout",
        &IDLE_SECONDS.to_string(),
        "-gpu",
        spec.gpu.emulator_value(),
        "-memory",
        &spec.memory_mb.to_string(),
        "-cores",
        &spec.cores.to_string(),
    ]
    .iter()
    .map(|argument| (*argument).to_owned())
    .chain(
        // The user-mode network's `restrict` drops every packet the guest sends out; the
        // Wi-Fi and the radio network each have their own. The emulator would hand its Wi-Fi to
        // a program beside it that has a network of its own and never hears of `restrict`, so
        // that is turned off and the emulator carries the Wi-Fi itself.
        spec.block_network
            .then_some([
                "-feature",
                "-WiFiPacketStream",
                "-wifi-user-mode-options",
                "restrict=on",
                "-network-user-mode-options",
                "restrict=on",
            ])
            .into_iter()
            .flatten()
            // A guest that restarts comes back without the rules that isolate it, so the emulator
            // ends instead. What follows `-qemu` is for the virtual machine, so this is last.
            .chain(["-qemu", "-no-reboot"])
            .map(str::to_owned),
    )
    .collect()
}

/// Whether the booted guest shows its home screen. In the sandbox its Bluetooth is turned off
/// with the same command, seconds before the crash that would open a dialog. Android's question
/// whether to close an app that does not respond is answered here, as nobody holds the device yet:
/// the app ends, and Android starts its own ones again.
pub(crate) async fn home_shows(adb: &Adb, serial: &str) -> Result<(), &'static str> {
    let shows = match adb
        .shell(
            serial,
            &home_question(cfg!(target_os = "macos")),
            Duration::from_secs(15),
        )
        .await
    {
        Ok(output) => crate::parse::home_shows(&output.output()),
        Err(_) => Err("Android does not say what it shows"),
    };
    if shows == Err(crate::parse::NOT_RESPONDING) {
        let closed = adb
            .shell(serial, CLOSE_DIALOGS, Duration::from_secs(15))
            .await
            .is_ok_and(|output| output.succeeded());
        if closed {
            eprintln!(
                "warning: Closed Android's dialog about an app that does not respond while \
                 {serial} starts. This machine is slow for an emulator."
            );
        }
    }
    shows
}

const CLOSE_DIALOGS: &str = "am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS";

/// Why an emulator ended before Android ran. Without hardware acceleration none starts, so that
/// comes first, in the words of `doctor android --serve`: an account can lose `/dev/kvm` after a
/// check that passed.
fn stopped_while_starting(status: &str, acceleration: &CheckLine, log: &str) -> String {
    let stopped = format!("The emulator stopped while starting ({status})");
    if acceleration.status == check::Status::Fail {
        format!("{stopped}. {} Its log says: {log}", acceleration.message)
    } else {
        format!("{stopped}: {log}")
    }
}

fn home_question(sandboxed: bool) -> String {
    let home = crate::parse::HOME_QUESTION;
    if sandboxed {
        format!("{}; {home}", isolation::TURN_BLUETOOTH_OFF)
    } else {
        home.to_owned()
    }
}

/// Whether the screen shows more than one colour: a booted system that has not drawn yet sends
/// a black picture.
pub(crate) async fn screen_draws(adb: &Adb, serial: &str) -> bool {
    let Ok(data) = adb
        .exec(
            serial,
            "screencap -p",
            Duration::from_secs(15),
            crate::adb::EXEC_LIMIT,
        )
        .await
    else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        let Ok(image) = image::load_from_memory_with_format(&data, image::ImageFormat::Png) else {
            return false;
        };
        let image = image.to_rgba8();
        let mut pixels = image.pixels().step_by(97);
        let Some(first) = pixels.next() else {
            return false;
        };
        pixels.any(|pixel| pixel != first)
    })
    .await
    .unwrap_or(false)
}

/// The renderer the guest's SurfaceFlinger reports (`GLES: <vendor>, <renderer>, <version>`).
pub async fn renderer(adb: &Adb, serial: &str) -> Option<String> {
    let output = adb
        .shell(
            serial,
            "dumpsys SurfaceFlinger | grep -m1 'GLES:'",
            Duration::from_secs(10),
        )
        .await
        .ok()?;
    let line = output.output();
    let line = line.trim().strip_prefix("GLES:")?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::avd::{GpuMode, Profile};
    use crate::ports::{CONSOLE_PORTS, reserve};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::Path;
    use tokio::io::AsyncReadExt;

    #[test]
    fn only_a_sandboxed_guest_loses_its_bluetooth() {
        assert!(home_question(true).starts_with(isolation::TURN_BLUETOOTH_OFF));
        assert_eq!(home_question(false), crate::parse::HOME_QUESTION);
    }

    #[tokio::test]
    async fn a_dialog_nobody_would_answer_is_closed_while_the_emulator_starts() {
        use crate::fake_adb::{FakeAdb, Reply};
        use std::sync::atomic::{AtomicBool, Ordering};

        for (window, closes) in [
            ("Application Not Responding: com.example.launcher", true),
            ("com.example.app/.Main", false),
        ] {
            let closed = AtomicBool::new(false);
            let fake = FakeAdb::start(move |command| {
                if command == CLOSE_DIALOGS {
                    closed.store(true, Ordering::SeqCst);
                    return Reply::ok("Broadcast completed: result=0");
                }
                let window = if closed.load(Ordering::SeqCst) {
                    "com.example.launcher/.Launcher"
                } else {
                    window
                };
                Reply::ok(format!(
                    "set_up=1\nhome=com.example.launcher/.Launcher\n  \
                     mCurrentFocus=Window{{1f u0 {window}}}\n"
                ))
            })
            .await;
            assert!(home_shows(&fake.adb(), "emulator-5600").await.is_err());
            assert_eq!(fake.saw(CLOSE_DIALOGS), closes);
            let then = home_shows(&fake.adb(), "emulator-5600").await;
            assert_eq!(then.is_ok(), closes, "{then:?}");
        }
    }

    /// An SDK whose `emulator/emulator` is a script: it fails unless the worker's marker for its
    /// AVD is already on disk, announces itself like the emulator does, and then keeps running
    /// with the emulator's command line under the SDK's emulator folder, as QEMU does.
    pub fn fake_sdk_with_emulator(root: &Path, markers: &Path) -> Sdk {
        fake_sdk_running(root, markers, r#"/bin/bash -c 'while :; do sleep 1; done'"#)
    }

    /// The same, listening on its gRPC port and appending a line to `calls` for each connection
    /// that sends something.
    fn fake_sdk_listening(root: &Path, markers: &Path, calls: &Path) -> Sdk {
        let listen = format!(
            r#"/usr/bin/perl -MIO::Socket::INET -e '
                my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => '"$grpc"', Listen => 5, ReuseAddr => 1) or die;
                while (my $c = $s->accept) {{
                    if ($c->sysread(my $data, 3) > 0) {{
                        open(my $file, ">>", "{}"); print $file "$data\n"; close($file);
                    }}
                }}'"#,
            calls.display()
        );
        fake_sdk_running(root, markers, &listen)
    }

    fn fake_sdk_running(root: &Path, markers: &Path, program: &str) -> Sdk {
        let sdk = crate::sdk::tests::fake_sdk(root);
        let script = format!(
            r#"#!/bin/bash
name=""; port=""; grpc=""; gpu=""
args=("$@")
for ((i = 0; i < ${{#args[@]}}; i++)); do
    case "${{args[$i]}}" in
        -avd) name="${{args[$((i + 1))]}}" ;;
        -port) port="${{args[$((i + 1))]}}" ;;
        -grpc) grpc="${{args[$((i + 1))]}}" ;;
        -gpu) gpu="${{args[$((i + 1))]}}" ;;
    esac
done
[ -f "{markers}/emulator-$name.json" ] || {{ echo "no marker for $name in /Users/someone/worker" >&2; exit 3; }}
[ "$gpu" != host ] || {{ echo "no usable GPU" >&2; exit 4; }}
mkdir -p "$TMPDIR/avd/running"
printf 'port.serial=%s\nport.adb=%s\navd.name=%s\ngrpc.port=%s\ngrpc.token=fake-token\ncmdline=%s\n' \
    "$port" "$((port + 1))" "$name" "$grpc" "$*" > "$TMPDIR/avd/running/pid_$$.ini"
exec -a "$0" {program} "$0" "$@"
"#,
            markers = markers.display()
        );
        let path = sdk.emulator();
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        sdk
    }

    pub fn spec(sdk: &Sdk) -> AvdSpec {
        AvdSpec {
            image: sdk.image(None, "arm64-v8a").unwrap(),
            profile: Profile::named("phone").unwrap(),
            memory_mb: 2048,
            cores: 2,
            gpu: GpuMode::Software,
            block_network: false,
        }
    }

    /// Ports nobody else has. All tests share one folder, because those that run side by side
    /// would otherwise each take the first pair that is free.
    pub fn ports() -> Reservation {
        let folder = std::env::temp_dir().join("tether-android-host-test-ports");
        reserve(&folder, CONSOLE_PORTS, None).unwrap()
    }

    /// Waits until the fake has announced itself (it has passed its marker check by then).
    pub async fn announced(emulator: &Emulator) -> Announcement {
        for _ in 0..100 {
            // The fake is proven once it has replaced its shell with its own command line.
            if let Some(announcement) = emulator.announcement()
                && emulator.verify().is_ok()
            {
                return announcement;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("the fake emulator never announced itself");
    }

    #[tokio::test]
    async fn the_marker_is_written_before_the_emulator_starts_and_stop_removes_it() {
        let folder = tempfile::tempdir().unwrap();
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        let sdk = fake_sdk_with_emulator(&folder.path().join("sdk"), &world.markers());
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
        let options = StartOptions::default();
        let mut emulator = Emulator::launch(&world, &sdk, &avd, &spec, ports(), &options)
            .await
            .unwrap();
        let announcement = announced(&emulator).await;
        assert_eq!(announcement.console_port, Some(emulator.console_port()));
        assert_eq!(announcement.grpc_token.as_deref(), Some("fake-token"));
        assert!(!announcement.has_window);
        let process = emulator.verify().unwrap();
        assert_eq!(process.argument("-avd"), Some(avd.name.as_str()));
        assert!(emulator.exited().is_none());
        assert_eq!(world.read_markers().len(), 1);
        emulator.stop(&world).await.unwrap();
        assert!(world.read_markers().is_empty());
        assert!(ProcessIdentity::of(process.pid).is_none_or(|now| now != process));
    }

    #[tokio::test]
    async fn the_heartbeat_starts_with_the_process_and_goes_on_after_a_failure() {
        let folder = tempfile::tempdir().unwrap();
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        let calls = folder.path().join("calls");
        let sdk = fake_sdk_listening(&folder.path().join("sdk"), &world.markers(), &calls);
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
        let options = StartOptions {
            heartbeat: Duration::from_millis(100),
            ..StartOptions::default()
        };
        let mut emulator = Emulator::launch(&world, &sdk, &avd, &spec, ports(), &options)
            .await
            .unwrap();
        // No boot wait: the fake never boots, and the heartbeat still reaches it. It closes each
        // connection without an answer, so each call fails; the heartbeat keeps calling.
        for _ in 0..200 {
            if fs::read_to_string(&calls).is_ok_and(|text| text.lines().count() >= 2) {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        let seen = fs::read_to_string(&calls).unwrap_or_default();
        assert!(seen.lines().count() >= 2, "{seen}");
        assert!(
            seen.lines().all(|line| line == "PRI"),
            "HTTP/2 begins with PRI: {seen}"
        );
        emulator.stop(&world).await.unwrap();
    }

    #[tokio::test]
    async fn the_heartbeat_sends_no_token_to_another_process() {
        let folder = tempfile::tempdir().unwrap();
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        // This fake announces its gRPC port and never listens there; this test process does.
        let sdk = fake_sdk_with_emulator(&folder.path().join("sdk"), &world.markers());
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
        let ports = ports();
        let (_, calls) = crate::grpc::tests::fake_grpc_on(ports.grpc, "fake-token").await;
        let options = StartOptions {
            heartbeat: Duration::from_millis(50),
            ..StartOptions::default()
        };
        let mut emulator = Emulator::launch(&world, &sdk, &avd, &spec, ports, &options)
            .await
            .unwrap();
        announced(&emulator).await;
        sleep(Duration::from_millis(300)).await;
        assert!(calls.lock().unwrap().is_empty());
        emulator.stop(&world).await.unwrap();
    }

    #[tokio::test]
    async fn an_emulator_its_marker_no_longer_proves_is_still_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        let sdk = fake_sdk_with_emulator(&folder.path().join("sdk"), &world.markers());
        let spec = spec(&sdk);
        for dropped in [false, true] {
            let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
            let mut emulator =
                Emulator::launch(&world, &sdk, &avd, &spec, ports(), &StartOptions::default())
                    .await
                    .unwrap();
            announced(&emulator).await;
            let process = emulator.verify().unwrap();
            // As after the clock was set back: the process looks older than its marker.
            emulator.marker.written = u64::MAX;
            assert!(emulator.verify().is_err());
            if dropped {
                drop(emulator);
                for _ in 0..100 {
                    if !process.is_alive() {
                        break;
                    }
                    sleep(Duration::from_millis(50)).await;
                }
            } else {
                emulator.stop(&world).await.unwrap();
            }
            assert!(!process.is_alive());
        }
    }

    #[tokio::test]
    async fn dropping_an_emulator_stops_its_process() {
        let folder = tempfile::tempdir().unwrap();
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        let sdk = fake_sdk_with_emulator(&folder.path().join("sdk"), &world.markers());
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
        let emulator =
            Emulator::launch(&world, &sdk, &avd, &spec, ports(), &StartOptions::default())
                .await
                .unwrap();
        announced(&emulator).await;
        let process = emulator.verify().unwrap();
        drop(emulator);
        for _ in 0..100 {
            if !process.is_alive() {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert!(!process.is_alive());
        // The marker stays for recovery.
        assert_eq!(world.read_markers().len(), 1);
    }

    #[tokio::test]
    async fn an_emulator_that_ends_while_starting_is_reported_with_its_log() {
        let folder = tempfile::tempdir().unwrap();
        let (world, _) = World::open(&folder.path().join("world")).unwrap();
        // The fake looks for markers somewhere else, so it finds none and exits at once.
        let elsewhere = folder.path().join("elsewhere");
        let sdk = fake_sdk_with_emulator(&folder.path().join("sdk"), &elsewhere);
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
        let options = StartOptions {
            console_timeout: Duration::from_secs(10),
            ..StartOptions::default()
        };
        let mut emulator = Emulator::launch(&world, &sdk, &avd, &spec, ports(), &options)
            .await
            .unwrap();
        let adb = Adb::new(folder.path().join("no-adb.sock"));
        let retiring = std::sync::atomic::AtomicBool::new(false);
        let error = emulator
            .wait_for_boot(&adb, &options, &retiring)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("stopped while starting"), "{error}");
        assert!(error.contains("no marker for"), "{error}");
        assert!(!error.contains(folder.path().to_str().unwrap()), "{error}");
        assert!(!error.contains("someone"), "{error}");
    }

    #[test]
    fn a_start_without_hardware_acceleration_says_so_in_the_words_of_the_doctor() {
        use crate::check::Status;
        let refused =
            "/dev/kvm is present but this user cannot open it. Add the user to the kvm group.";
        let line = |status, message: &str| CheckLine::new("serve_acceleration", status, message);
        assert_eq!(
            stopped_while_starting(
                "exit status: 1",
                &line(Status::Fail, refused),
                "ERROR | no."
            ),
            format!(
                "The emulator stopped while starting (exit status: 1). {refused} Its log says: ERROR | no."
            )
        );
        assert_eq!(
            stopped_while_starting("exit status: 1", &line(Status::Ok, "It opens."), "PANIC: x"),
            "The emulator stopped while starting (exit status: 1): PANIC: x"
        );
    }

    #[tokio::test]
    async fn a_crash_leaves_no_copy_of_the_memory() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "ulimit -Sc; ulimit -Hc; kill -SEGV $$"]);
        without_core_dumps(&mut command);
        let output = command.output().await.unwrap();
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "0\n0\n");
        assert_eq!(output.status.signal(), Some(libc::SIGSEGV));
        assert!(!output.status.core_dumped());
    }

    #[test]
    fn ports_are_proven_by_the_announcement_and_the_listeners() {
        let announcement = Announcement {
            pid: 7,
            avd_name: Some("x".into()),
            console_port: Some(5600),
            adb_port: Some(5601),
            grpc_port: Some(8600),
            grpc_token: Some("t".into()),
            has_window: false,
        };
        let all: BTreeSet<u16> = [5600, 5601, 8600].into();
        let ports = [5600, 5601, 8600];
        check_ports(&announcement, &ports, &all).unwrap();
        let missing: BTreeSet<u16> = [5600, 5601].into();
        assert!(check_ports(&announcement, &ports, &missing).is_err());
        for changed in [
            Announcement {
                grpc_port: Some(8602),
                ..announcement.clone()
            },
            Announcement {
                grpc_token: None,
                ..announcement.clone()
            },
            Announcement {
                has_window: true,
                ..announcement.clone()
            },
            Announcement {
                adb_port: Some(5603),
                ..announcement.clone()
            },
        ] {
            assert!(check_ports(&changed, &ports, &all).is_err(), "{changed:?}");
        }
    }

    #[tokio::test]
    async fn recovery_stops_a_crashed_workers_emulator_and_nothing_else() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("world");
        let (world, _) = World::open(&root).unwrap();
        let sdk = fake_sdk_with_emulator(&folder.path().join("sdk"), &world.markers());
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &crate::avd::new_name(true), &spec).unwrap();
        let emulator =
            Emulator::launch(&world, &sdk, &avd, &spec, ports(), &StartOptions::default())
                .await
                .unwrap();
        announced(&emulator).await;
        let ours = emulator.verify().unwrap();

        // The worker dies without stopping anything.
        std::mem::forget(emulator);
        drop(world);

        let (world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.stopped, vec![avd.name.clone()]);
        assert_eq!(recovery.deleted, vec![avd.name.clone()]);
        assert!(!ours.is_alive());
        assert!(!avd.folder.exists());
        assert!(world.read_markers().is_empty());
    }

    #[tokio::test]
    async fn recovery_stops_an_emulator_that_had_not_announced_itself() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("world");
        let (world, _) = World::open(&root).unwrap();
        let sdk = crate::sdk::tests::fake_sdk(&folder.path().join("sdk"));
        let name = crate::avd::new_name(true);
        let spec = spec(&sdk);
        let avd = crate::avd::create(&world, &name, &spec).unwrap();
        // The marker without a process: the worker ended right after the start.
        let marker = Marker::new(MarkerKind::Emulator, name.clone(), &sdk.emulator_folder());
        world.write_marker(&marker).unwrap();
        let (mut child, identity) = stand_in(&sdk.emulator(), &name).await;
        assert!(marker.proves(&identity));
        drop(world);

        let (world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.stopped, vec![name.clone()], "{recovery:?}");
        assert!(!identity.is_alive());
        // Deleted only once the process was gone.
        assert!(!avd.folder.exists());
        assert!(world.read_markers().is_empty());
        assert!(child.wait().await.unwrap().signal().is_some());
    }

    /// Use one process with a fixed command line. Once it signals readiness it
    /// waits on our pipe without starting other processes or announcing the AVD.
    async fn stand_in(program: &Path, name: &str) -> (Child, ProcessIdentity) {
        let mut command = Command::new("/bin/sh");
        command.as_std_mut().arg0(program);
        let mut child = command
            .args(["-c", "printf x; read -r line", "sh", "-avd", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut ready = child.stdout.take().unwrap();
        let byte = timeout(Duration::from_secs(5), ready.read_u8())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(byte, b'x');
        let identity = ProcessIdentity::of(child.id().unwrap() as i32).unwrap();
        assert_eq!(Path::new(&identity.command[0]), program);
        assert_eq!(identity.argument("-avd"), Some(name));
        (child, identity)
    }

    #[tokio::test]
    async fn recovery_leaves_alone_what_its_markers_do_not_prove() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("world");
        let (world, _) = World::open(&root).unwrap();
        let sdk = crate::sdk::tests::fake_sdk(&folder.path().join("sdk"));
        let name = crate::avd::new_name(true);
        let avd = crate::avd::create(&world, &name, &spec(&sdk)).unwrap();
        let running = world.tmp().join("avd/running");
        fs::create_dir_all(&running).unwrap();

        // Started before the marker was written, with the right program folder and AVD name:
        // its start time gives it away.
        let (mut older, older_identity) = stand_in(&sdk.emulator(), &name).await;
        timeout(Duration::from_secs(5), async {
            while ProcessIdentity::clock_now().unwrap() <= older_identity.started {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let mut marker = Marker::new(MarkerKind::Emulator, name.clone(), &sdk.emulator_folder());
        fs::write(
            running.join(format!("pid_{}.ini", older_identity.pid)),
            format!("avd.name={name}\n"),
        )
        .unwrap();

        // Started after the marker, but not from the SDK's emulator folder; the marker records
        // its process id as if the emulator's id had been taken over by it.
        let (mut other, other_identity) = stand_in(Path::new("/bin/sh"), &name).await;
        marker.process = Some(other_identity.clone());
        world.write_marker(&marker).unwrap();
        drop(world);

        let (world, recovery) = World::open(&root).unwrap();
        assert!(recovery.stopped.is_empty(), "{recovery:?}");
        assert!(
            older_identity.is_alive(),
            "a process older than the marker must be left alone"
        );
        assert!(
            other_identity.is_alive(),
            "a process from another program must be left alone"
        );
        // They use the device, so its files and the marker stay.
        assert_eq!(recovery.kept, vec![name.clone()]);
        assert!(avd.folder.exists());
        assert_eq!(world.read_markers().len(), 1);
        older.kill().await.unwrap();
        other.kill().await.unwrap();
    }

    #[test]
    fn starts_without_window_sound_saved_state_or_reports() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = crate::sdk::tests::fake_sdk(folder.path());
        let mut spec = spec(&sdk);
        let line = arguments("TetherTest-x", 5600, 8600, &spec).join(" ");
        for part in [
            "-no-window",
            "-no-audio",
            "-no-snapshot",
            "-no-metrics",
            "-crash-report-mode never",
            "-port 5600",
            "-grpc 8600",
            "-grpc-use-token",
            "-idle-grpc-timeout 120",
            if cfg!(target_os = "linux") {
                "-gpu lavapipe "
            } else {
                "-gpu swiftshader "
            },
        ] {
            assert!(line.contains(part), "{part} in {line}");
        }
        assert!(!line.contains("restrict") && !line.contains("-feature"));
        spec.block_network = true;
        let line = arguments("TetherTest-x", 5600, 8600, &spec).join(" ");
        assert!(line.ends_with(
            "-feature -WiFiPacketStream -wifi-user-mode-options restrict=on \
             -network-user-mode-options restrict=on -qemu -no-reboot"
        ));
    }
}
