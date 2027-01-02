//! The Android host: one private world, one private adb server and exactly one emulator, for
//! one lease. After the lease the worker closes the folder and its process ends.
//!
//! A lease makes a new virtual device from an installed system image and a device model,
//! starts it without window, sound or saved state, waits until Android answers and draws, and
//! opens a session on it. Releasing it ends the session, stops the emulator and deletes the
//! device. A device can also be made first and started later ([`AndroidHost::prepare`]), which is
//! how a worker of a fleet offers one: it stops and starts again with its data until it is
//! released. Starting and stopping run in tasks the host owns, so a caller that gives up halfway
//! never leaves a half-started emulator or half-deleted files behind: the task finishes, and the
//! host's state says where it stands. The machine must have room for the emulator, checked before
//! the device is made and again before the emulator starts. Nothing here names a host path: the
//! device is known by the worker's own AVD name.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::{DeviceBackend, DeviceSession};
use tether_core::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceResult, DeviceState,
    SimulatorDetails,
};

use crate::HostError;
use crate::adb::{Adb, AdbServer};
use crate::avd::{self, Avd, AvdSpec, GpuMode, Profile};
use crate::capacity::Room;
use crate::emulator::{Emulator, RETIRING, StartOptions, renderer};
use crate::gate::Gate;
use crate::isolation::Isolation;
use crate::ports;
use crate::reader;
use crate::sdk::{Sdk, SystemImage, host_abi};
use crate::services::DeviceServices;
use crate::session::{AndroidSession, SessionParts};
use crate::world::{AvdFiles, Recovery, World, is_worker_avd_name};

/// The id the host's devices give as their backend.
pub const BACKEND_ID: &str = "android-host";
/// How long a release waits for requests under way before it stops the emulator.
pub const DRAIN_TIME: Duration = Duration::from_secs(10);

/// How a host is set up.
#[derive(Debug, Clone)]
pub struct HostOptions {
    /// The worker's private folder (absolute). Created 0700 when missing.
    pub root: PathBuf,
    /// The Android SDK; found from `ANDROID_HOME`, `ANDROID_SDK_ROOT` or the usual place when
    /// `None`.
    pub sdk: Option<PathBuf>,
    /// The UI tree reader; looked up beside the executable when `None`. Without it the tree
    /// comes from `uiautomator`.
    pub agent_dex: Option<PathBuf>,
    /// Gives devices the `TetherTest-` names test runs on a shared machine must use.
    pub test_names: bool,
    /// Time limits of the start.
    pub start: StartOptions,
    /// Where workers of this user reserve ports ([`ports::shared_folder`]).
    pub ports_folder: PathBuf,
    /// Console ports to choose from.
    pub consoles: RangeInclusive<u16>,
    /// A fixed gRPC port, as a device slot on a shared machine hands out; chosen beside the
    /// console port when `None`.
    pub grpc: Option<u16>,
}

impl HostOptions {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            sdk: None,
            agent_dex: None,
            test_names: false,
            start: StartOptions::default(),
            ports_folder: ports::shared_folder(),
            consoles: ports::CONSOLE_PORTS,
            grpc: None,
        }
    }
}

/// What a lease asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct LeaseRequest {
    /// `android-35`, `android-35;google_apis` or a full package path; the best installed image
    /// when `None`.
    pub image: Option<String>,
    /// `phone`, `phone-live`, `pixel-9`, `small-phone` or `tablet`.
    pub profile: String,
    pub memory_mb: u32,
    pub cores: u32,
    /// Chosen from the machine when `None`; a start with the GPU that fails is then tried once
    /// more with the CPU.
    pub gpu: Option<GpuMode>,
    /// Cuts the device off from every network (the emulator's `restrict=on`); adb still works.
    pub block_network: bool,
    /// The device's name, for a test run that must know it before the start. Must be a name a
    /// worker gives; a new one is made when `None`.
    pub name: Option<String>,
}

impl Default for LeaseRequest {
    fn default() -> Self {
        Self {
            image: None,
            profile: "phone".into(),
            memory_mb: 2048,
            cores: 2,
            gpu: None,
            block_network: false,
            name: None,
        }
    }
}

/// The running emulator handed to the lease.
#[derive(Debug, Clone, PartialEq)]
pub struct Lease {
    /// The device id: the worker's AVD name.
    pub id: String,
    /// `system-images;android-35;google_apis;arm64-v8a`.
    pub image: String,
    pub profile: &'static str,
    pub gpu: GpuMode,
    pub os_version: String,
    /// What the guest's SurfaceFlinger draws with (`GLES: …`), when it says.
    pub renderer: Option<String>,
    /// What keeps its apps from this machine's loopback.
    pub isolation: Isolation,
}

/// Puts files into the folder of a new device before it first starts, for a device that begins as
/// a copy of a saved one. What it says when it fails is shown as it is, so it names no path.
pub type Fill = Box<dyn FnOnce(&Path) -> Result<(), String> + Send>;

/// A device made for later: it has its files and does not run yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// How the device is listed while it is shut down.
    pub descriptor: DeviceDescriptor,
    pub image: SystemImage,
    /// The mode its first start tries.
    pub gpu: GpuMode,
}

/// Where the host stands.
#[derive(Debug, Clone, PartialEq)]
pub enum HostState {
    /// No emulator; a lease can start one.
    Empty,
    /// A device made with [`AndroidHost::prepare`] that does not run.
    Prepared {
        id: String,
    },
    Starting,
    Running(Lease),
    Ending,
    /// A stop or a deletion failed. The device keeps its files (and its process, when that did
    /// not end) until [`AndroidHost::release`] succeeds.
    Stuck {
        id: String,
        reason: String,
    },
}

#[derive(Clone)]
struct Prepared {
    // Reserve the registration for this start before publishing the stopped row.
    // A failed start may be retried. A completed stop retires the registration.
    registration: String,
    // Reserved for the first stopped row after this run, even when the
    // process exits by itself before the host can collect it.
    after_stop: String,
    avd: Avd,
    files: Arc<AvdFiles>,
    spec: AvdSpec,
    /// The host chose the GPU mode, so a start that fails with the GPU tries the CPU.
    automatic: bool,
    /// The row of the device while it is shut down.
    descriptor: DeviceDescriptor,
}

impl Prepared {
    fn row(&self, state: DeviceState) -> DeviceDescriptor {
        DeviceDescriptor {
            state,
            ..self.descriptor.clone()
        }
    }
}

#[derive(PartialEq)]
enum WhenRunning {
    Stop,
    Refuse,
}

struct Held {
    /// Set for a device that can stop and start again with its data.
    prepared: Option<Arc<Prepared>>,
    lease: Lease,
    session: Arc<AndroidSession>,
    descriptor: DeviceDescriptor,
    emulator: Emulator,
}

struct Stuck {
    id: String,
    /// `None` once the process is gone and only the files are left.
    emulator: Option<Emulator>,
    reason: String,
}

enum Phase {
    Empty,
    /// The row of the device that starts, once it is one a client may know.
    Starting(Option<Arc<Prepared>>),
    Prepared(Arc<Prepared>),
    Running(Box<Held>),
    /// A device that shuts down and keeps its files.
    Stopping(Arc<Prepared>),
    /// The id of the device that is being stopped and deleted.
    Ending(String),
    Stuck(Box<Stuck>),
}

/// A start that failed: why, whether the emulator ended by itself, and the emulator where one was
/// launched. Whoever called decides what becomes of it.
struct Failed {
    error: HostError,
    ended: bool,
    emulator: Option<Box<Emulator>>,
}

impl From<HostError> for Failed {
    fn from(error: HostError) -> Self {
        Self {
            error,
            ended: false,
            emulator: None,
        }
    }
}

/// Refuses when the machine has no room for an emulator with this much memory (in MiB).
pub(crate) type RoomCheck = Box<dyn Fn(u32) -> Result<(), HostError> + Send + Sync>;

struct Inner {
    world: World,
    sdk: Sdk,
    client: Adb,
    options: HostOptions,
    phase: Mutex<Phase>,
    /// Set once shutting down began: nothing more is admitted.
    retiring: AtomicBool,
    room: RoomCheck,
}

/// The host. Hold one per worker folder; a second on the same folder fails with
/// [`HostError::Busy`]. Dropping it gives up a start under way and kills a running emulator, whose
/// files wait for the next worker's recovery; [`AndroidHost::shut_down`] ends it properly.
pub struct AndroidHost {
    inner: Arc<Inner>,
    adb: tokio::sync::Mutex<Option<AdbServer>>,
    recovery: Recovery,
}

impl std::fmt::Debug for AndroidHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AndroidHost")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl Drop for AndroidHost {
    fn drop(&mut self) {
        // A start under way runs in a task of its own: without this it would finish the boot.
        self.inner.retiring.store(true, Ordering::Release);
    }
}

impl AndroidHost {
    /// Locks the folder, recovers what a crashed worker left behind and starts the private adb
    /// server.
    pub async fn open(options: HostOptions) -> Result<Self, HostError> {
        let sdk = Sdk::locate(options.sdk.as_deref())?;
        let root = options.root.clone();
        // Recovery may wait for processes to stop: off the async threads.
        let (world, recovery) = tokio::task::spawn_blocking(move || World::open(&root))
            .await
            .map_err(|error| HostError::Setup(error.to_string()))??;
        let server = AdbServer::start(&world, &sdk.adb()).await?;
        let client = server.client();
        let devices = world.avd_home();
        let room: RoomCheck = Box::new(move |memory_mb| Room::now(&devices).check(memory_mb));
        Ok(Self::assemble(
            world,
            sdk,
            client,
            Some(server),
            options,
            recovery,
            room,
        ))
    }

    fn assemble(
        world: World,
        sdk: Sdk,
        client: Adb,
        server: Option<AdbServer>,
        options: HostOptions,
        recovery: Recovery,
        room: RoomCheck,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                world,
                sdk,
                client,
                options,
                phase: Mutex::new(Phase::Empty),
                retiring: AtomicBool::new(false),
                room,
            }),
            adb: tokio::sync::Mutex::new(server),
            recovery,
        }
    }

    /// What recovery found when the folder was opened.
    pub fn recovery(&self) -> &Recovery {
        &self.recovery
    }

    /// A client of the worker's own adb server.
    pub fn adb(&self) -> Adb {
        self.inner.client.clone()
    }

    pub fn sdk(&self) -> &Sdk {
        &self.inner.sdk
    }

    pub fn state(&self) -> HostState {
        match &*self.inner.phase() {
            Phase::Empty => HostState::Empty,
            Phase::Starting(_) => HostState::Starting,
            Phase::Prepared(prepared) => HostState::Prepared {
                id: prepared.avd.name.clone(),
            },
            Phase::Running(held) => HostState::Running(held.lease.clone()),
            Phase::Stopping(_) | Phase::Ending(_) => HostState::Ending,
            Phase::Stuck(stuck) => HostState::Stuck {
                id: stuck.id.clone(),
                reason: stuck.reason.clone(),
            },
        }
    }

    /// Starts the host's one emulator and returns once it can be used. The start runs in a
    /// task of the host's own: a caller that stops waiting leaves it to finish, and the
    /// emulator it starts is the host's to release.
    pub async fn lease(&self, request: &LeaseRequest) -> Result<Lease, HostError> {
        let name = self.name(request)?;
        self.inner.begin()?;
        let start = self.inner.clone().start(name.clone(), request.clone());
        self.inner.own(name, "start", start).await
    }

    fn name(&self, request: &LeaseRequest) -> Result<String, HostError> {
        match &request.name {
            Some(name) if is_worker_avd_name(name) => Ok(name.clone()),
            Some(name) => Err(HostError::Setup(format!(
                "{name} is not a name a worker gives a virtual device."
            ))),
            None => Ok(avd::new_name(self.inner.options.test_names)),
        }
    }

    /// Checks `request` against this machine and the installed images, and changes nothing.
    pub fn check(&self, request: &LeaseRequest) -> Result<(), HostError> {
        self.name(request)?;
        let spec = self.inner.spec(request)?;
        self.inner.check_admitted()?;
        (self.inner.room)(spec.memory_mb)
    }

    /// Makes the host's one device and leaves it shut down. `fill` puts the files of a saved
    /// device into it. The device starts with [`AndroidHost::power_on`], may be shut down and
    /// started again with its data, and is deleted by [`AndroidHost::release`]. When it cannot
    /// be made, nothing of it stays (or the host is [`HostState::Stuck`]).
    pub async fn prepare(
        &self,
        request: &LeaseRequest,
        fill: Option<Fill>,
    ) -> Result<Made, HostError> {
        let name = self.name(request)?;
        self.inner.begin()?;
        let making = self.inner.clone().make(name.clone(), request.clone(), fill);
        self.inner.own(name, "making of the device", making).await
    }

    /// Starts the prepared device and returns once it can be used. A start that fails leaves the
    /// device shut down, so it can be tried again.
    pub async fn power_on(&self, id: &str) -> Result<Lease, HostError> {
        self.start_selected(id, None).await
    }

    /// A comparison may start only the stopped registration the page selected.
    pub async fn start_selected(
        &self,
        id: &str,
        registration: Option<&str>,
    ) -> Result<Lease, HostError> {
        self.inner.check_admitted()?;
        // Check for an exited process and take that process under one lock.
        // A start never stops another caller's newly running emulator.
        let stopped = self
            .stop_selected(id, registration, WhenRunning::Refuse)
            .await?;
        let prepared = {
            let mut phase = self.inner.phase();
            self.inner.check_admitted()?;
            let prepared = match &*phase {
                Phase::Prepared(prepared) if prepared.avd.name == id => prepared.clone(),
                other if other.is(id) => {
                    return Err(HostError::Setup("The emulator is not stopped.".into()));
                }
                _ => return Err(DeviceError::DeviceNotFound(id.into()).into()),
            };
            if stopped != prepared.registration {
                return Err(DeviceError::DeviceNotFound(id.into()).into());
            }
            *phase = Phase::Starting(Some(prepared.clone()));
            prepared
        };
        let start = self.inner.clone().start_prepared(prepared);
        self.inner.own(id.to_owned(), "start", start).await
    }

    /// Ends the sessions of the running device and shuts it down; its files stay. Only for a
    /// device made with [`AndroidHost::prepare`].
    pub async fn power_off(&self, id: &str) -> Result<(), HostError> {
        self.stop_selected(id, None, WhenRunning::Stop)
            .await
            .map(drop)
    }

    async fn stop_selected(
        &self,
        id: &str,
        registration: Option<&str>,
        running: WhenRunning,
    ) -> Result<String, HostError> {
        let (held, prepared) = {
            let mut phase = self.inner.phase();
            let prepared = match &mut *phase {
                Phase::Prepared(prepared) if prepared.avd.name == id => {
                    if registration.is_some_and(|token| token != prepared.registration)
                        || !prepared.files.current(&prepared.avd)
                    {
                        return Err(DeviceError::DeviceNotFound(id.into()).into());
                    }
                    return Ok(prepared.registration.clone());
                }
                Phase::Running(held) if held.lease.id == id => {
                    let ended = held.emulator.has_exited();
                    if !ended && running == WhenRunning::Refuse {
                        return Err(HostError::Setup("The emulator is not stopped.".into()));
                    }
                    let prepared = held.prepared.as_ref().ok_or_else(|| {
                        HostError::from(DeviceError::Unsupported("shutting down".into()))
                    })?;
                    let current = if ended {
                        &prepared.after_stop
                    } else {
                        held.session.registration()
                    };
                    if registration.is_some_and(|token| token != current)
                        || !prepared.files.current(&prepared.avd)
                    {
                        return Err(DeviceError::DeviceNotFound(id.into()).into());
                    }
                    prepared.clone()
                }
                other if other.is(id) => {
                    return Err(HostError::Setup(
                        "The emulator is starting or stopping. Try again when it has.".into(),
                    ));
                }
                _ => return Err(DeviceError::DeviceNotFound(id.into()).into()),
            };
            let stopping = Phase::Stopping(prepared.clone());
            match std::mem::replace(&mut *phase, stopping) {
                Phase::Running(held) => (held, prepared),
                _ => unreachable!("matched above, under the same lock"),
            }
        };
        let stop = self.inner.clone().stop_prepared(held, prepared);
        self.inner.own(id.to_owned(), "stop", stop).await
    }

    /// True only for a started device whose emulator has ended by itself.
    pub fn crashed(&self, id: &str) -> bool {
        self.inner.crashed(id)
    }

    /// Whether the device `id` runs and its emulator is still the process this host started.
    pub fn verify_running(&self, id: &str) -> Result<(), HostError> {
        match &*self.inner.phase() {
            Phase::Running(held) if held.lease.id == id => held.emulator.verify().map(|_| ()),
            other if other.is(id) => Err(HostError::Setup("The emulator does not run.".into())),
            _ => Err(DeviceError::DeviceNotFound(id.into()).into()),
        }
    }

    /// The adb services of the device `id` while it runs.
    pub fn services(&self, id: &str) -> Option<DeviceServices> {
        match &*self.inner.phase() {
            Phase::Running(held) if held.lease.id == id => Some(held.session.services()),
            _ => None,
        }
    }

    /// The lease running now.
    pub fn lease_now(&self) -> Option<Lease> {
        match &*self.inner.phase() {
            Phase::Running(held) => Some(held.lease.clone()),
            _ => None,
        }
    }

    /// The session of the device `id` while it runs, for its live pictures.
    pub fn session_now(&self, id: &str) -> Result<Arc<AndroidSession>, DeviceError> {
        match &*self.inner.phase() {
            Phase::Running(held) if held.lease.id == id => Ok(held.session.clone()),
            _ => Err(DeviceError::DeviceNotFound(id.into())),
        }
    }

    /// Ends the lease: no request of its session passes any more, the host waits a bounded
    /// time for those under way, stops the emulator and deletes the device. When the stop or
    /// the deletion fails the host keeps them (state [`HostState::Stuck`]) and a later call
    /// tries again.
    pub async fn release(&self, id: &str) -> Result<(), HostError> {
        let taken = loop {
            let another = {
                let mut phase = self.inner.phase();
                match &*phase {
                    Phase::Starting(_) => {
                        return Err(DeviceError::DeviceNotFound(id.into()).into());
                    }
                    other if !other.is(id) => {
                        return Err(DeviceError::DeviceNotFound(id.into()).into());
                    }
                    Phase::Ending(_) => true,
                    // Deleted once it has shut down.
                    Phase::Stopping(_) => false,
                    _ => break std::mem::replace(&mut *phase, Phase::Ending(id.to_owned())),
                }
            };
            let outcome = self.inner.ended(id).await;
            if another {
                // Another caller's release: its outcome is this one's too.
                return outcome;
            }
        };
        let finish = self.inner.clone().finish(taken);
        self.inner.own(id.to_owned(), "stop", finish).await
    }

    /// Admits nothing more, ends the lease (waiting for a start under way) and stops the adb
    /// server. The folder stays locked until the host is dropped.
    pub async fn shut_down(&self) -> Result<(), HostError> {
        self.inner.retiring.store(true, Ordering::Release);
        let limit = self.inner.options.start.boot_timeout + Duration::from_secs(120);
        let deadline = tokio::time::Instant::now() + limit;
        let mut result = Ok(());
        loop {
            let id = match &*self.inner.phase() {
                Phase::Empty => break,
                Phase::Prepared(prepared) => Some(prepared.avd.name.clone()),
                Phase::Running(held) => Some(held.lease.id.clone()),
                Phase::Stuck(stuck) => Some(stuck.id.clone()),
                Phase::Starting(_) | Phase::Stopping(_) | Phase::Ending(_) => None,
            };
            if let Some(id) = id {
                result = self.release(&id).await;
                if result.is_err() {
                    break;
                }
                continue;
            }
            if tokio::time::Instant::now() >= deadline {
                result = Err(HostError::TimedOut("the emulator to start or stop".into()));
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if let Some(server) = self.adb.lock().await.take() {
            server.stop(&self.inner.world).await;
        }
        if result.is_ok() {
            let inner = self.inner.clone();
            let _ = tokio::task::spawn_blocking(move || inner.world.stop_leftovers()).await;
        }
        result
    }
}

impl Phase {
    /// Whether this is about the device `id`.
    fn is(&self, id: &str) -> bool {
        match self {
            Self::Empty | Self::Starting(None) => false,
            Self::Starting(Some(prepared)) => prepared.avd.name == id,
            Self::Prepared(prepared) | Self::Stopping(prepared) => prepared.avd.name == id,
            Self::Running(held) => held.lease.id == id,
            Self::Ending(ending) => ending == id,
            Self::Stuck(stuck) => stuck.id == id,
        }
    }
}

impl Inner {
    fn crashed(&self, id: &str) -> bool {
        match &mut *self.phase() {
            Phase::Running(held) => held.lease.id == id && held.emulator.has_exited(),
            _ => false,
        }
    }

    fn phase(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.phase
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn set(&self, phase: Phase) {
        *self.phase() = phase;
    }

    /// Takes the host for one start: from empty to starting, unless it is shutting down.
    fn begin(&self) -> Result<(), HostError> {
        let mut phase = self.phase();
        self.check_admitted()?;
        if !matches!(*phase, Phase::Empty) {
            return Err(HostError::Setup(
                "This host already holds its one emulator.".into(),
            ));
        }
        *phase = Phase::Starting(None);
        Ok(())
    }

    /// Runs a start or a stop of the device `id` in a task of the host's own. If the work
    /// panics, what it left of the device is stopped and deleted, so the host never stays
    /// "starting" or "ending" for ever.
    async fn own<T: Send + 'static>(
        self: &Arc<Self>,
        id: String,
        what: &'static str,
        work: impl Future<Output = Result<T, HostError>> + Send + 'static,
    ) -> Result<T, HostError> {
        let inner = self.clone();
        tokio::spawn(async move {
            match tokio::spawn(work).await {
                Ok(result) => result,
                Err(error) => {
                    let _ = inner.clean_up(&id, None).await;
                    Err(HostError::Setup(format!("The {what} failed: {error}")))
                }
            }
        })
        .await
        .map_err(|error| HostError::Setup(format!("The {what} failed: {error}")))?
    }

    /// Waits for a stop of `id` that someone else began, and gives its outcome.
    async fn ended(&self, id: &str) -> Result<(), HostError> {
        loop {
            match &*self.phase() {
                Phase::Ending(ending) if ending == id => {}
                Phase::Stopping(stopping) if stopping.avd.name == id => {}
                Phase::Stuck(stuck) if stuck.id == id => {
                    return Err(HostError::Setup(stuck.reason.clone()));
                }
                _ => return Ok(()),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn check_admitted(&self) -> Result<(), HostError> {
        if self.retiring.load(Ordering::Acquire) {
            return Err(HostError::Setup(RETIRING.into()));
        }
        Ok(())
    }

    /// The start, from the request to a running session. On failure everything it made is
    /// removed again, or kept as [`Phase::Stuck`] when that fails.
    async fn start(
        self: Arc<Self>,
        name: String,
        request: LeaseRequest,
    ) -> Result<Lease, HostError> {
        let mut spec = match self.spec(&request) {
            Ok(spec) => spec,
            Err(error) => {
                self.set(Phase::Empty);
                return Err(error);
            }
        };
        let mut attempt = self.boot(&name, &spec).await;
        // A GPU the machine cannot drive ends the emulator as it starts; the CPU still can. The
        // host is empty again after a clean failure, and is taken anew: when it is stuck,
        // shutting down or taken by another lease meanwhile, the first failure stands.
        if let Err((error, true)) = &attempt
            && request.gpu.is_none()
            && spec.gpu == GpuMode::Hardware
            && self.begin().is_ok()
        {
            eprintln!(
                "warning: The emulator did not start with the GPU ({error}); trying the CPU."
            );
            spec.gpu = GpuMode::Software;
            attempt = self.boot(&name, &spec).await;
        }
        let emulator = match attempt {
            Ok(emulator) => emulator,
            Err((error, _)) => return Err(error),
        };
        match self
            .open_session(&emulator, &spec, uuid::Uuid::new_v4().to_string())
            .await
        {
            Ok((lease, session, descriptor)) => {
                let held = Held {
                    prepared: None,
                    lease: lease.clone(),
                    session,
                    descriptor,
                    emulator,
                };
                if let Err(error) = self.check_admitted() {
                    let _ = self.clone().finish(Phase::Running(Box::new(held))).await;
                    return Err(error);
                }
                self.set(Phase::Running(Box::new(held)));
                Ok(lease)
            }
            Err(error) => {
                let _ = self.clean_up(&name, Some(emulator)).await;
                Err(error)
            }
        }
    }

    /// Makes the device of [`AndroidHost::prepare`].
    async fn make(
        self: Arc<Self>,
        name: String,
        request: LeaseRequest,
        fill: Option<Fill>,
    ) -> Result<Made, HostError> {
        let checked = self.spec(&request).and_then(|spec| {
            (self.room)(spec.memory_mb)?;
            Ok(spec)
        });
        let spec = match checked {
            Ok(spec) => spec,
            Err(error) => {
                self.set(Phase::Empty);
                return Err(error);
            }
        };
        // A reservation failure may mean somebody else already owns the name.
        // No files from this attempt then need retiring.
        if let Err(error) = self.world.reserve_avd(&name) {
            self.set(Phase::Empty);
            return Err(error);
        }
        let inner = self.clone();
        let (device, made_of) = (name.clone(), spec.clone());
        // A saved device can be gigabytes: off the async threads.
        let made = tokio::task::spawn_blocking(move || {
            let avd = avd::create(&inner.world, &device, &made_of)?;
            let files = inner.world.pin_avd(&avd)?;
            if let Some(fill) = fill {
                fill(&avd.folder).map_err(HostError::Setup)?;
            }
            if !files.current(&avd) {
                return Err(HostError::Device(DeviceError::DeviceNotFound(device)));
            }
            Ok((avd, files))
        })
        .await
        .unwrap_or_else(|error| Err(HostError::Setup(error.to_string())));
        let (avd, files) = match made.and_then(|made| self.check_admitted().map(|()| made)) {
            Ok(made) => made,
            Err(error) => {
                let _ = self.clean_up(&name, None).await;
                return Err(error);
            }
        };
        let descriptor = DeviceDescriptor {
            state: DeviceState::Shutdown,
            ..descriptor(&name, &spec, &spec.image.version())
        };
        let made = Made {
            descriptor: descriptor.clone(),
            image: spec.image.clone(),
            gpu: spec.gpu,
        };
        self.set(Phase::Prepared(Arc::new(Prepared {
            registration: uuid::Uuid::new_v4().to_string(),
            after_stop: uuid::Uuid::new_v4().to_string(),
            avd,
            files,
            spec,
            automatic: request.gpu.is_none(),
            descriptor,
        })));
        Ok(made)
    }

    /// The start of a device that keeps its files. On failure the emulator is stopped and the
    /// device is shut down again, or stuck when that fails.
    async fn start_prepared(self: Arc<Self>, prepared: Arc<Prepared>) -> Result<Lease, HostError> {
        let id = prepared.avd.name.clone();
        let mut spec = prepared.spec.clone();
        let mut attempt = self
            .launch(&prepared.avd, &spec, Some(&prepared.files))
            .await;
        if let Err(failed) = &mut attempt
            && failed.ended
            && prepared.automatic
            && spec.gpu == GpuMode::Hardware
            && self.check_admitted().is_ok()
        {
            eprintln!(
                "warning: The emulator did not start with the GPU ({}); trying the CPU.",
                failed.error
            );
            let emulator = failed.emulator.take().map(|emulator| *emulator);
            self.halt(&id, emulator).await?;
            spec.gpu = GpuMode::Software;
            attempt = self
                .launch(&prepared.avd, &spec, Some(&prepared.files))
                .await;
        }
        let (error, emulator) = match attempt {
            Ok(emulator) => match self
                .open_session(&emulator, &spec, prepared.registration.clone())
                .await
            {
                Ok(_) if !prepared.files.current(&prepared.avd) => (
                    HostError::Device(DeviceError::DeviceNotFound(id.clone())),
                    Some(emulator),
                ),
                Ok((lease, session, _)) => {
                    // Shutting down waits for this start and then deletes the device.
                    self.set(Phase::Running(Box::new(Held {
                        lease: lease.clone(),
                        session,
                        descriptor: prepared.row(DeviceState::Booted),
                        emulator,
                        prepared: Some(prepared),
                    })));
                    return Ok(lease);
                }
                Err(error) => (error, Some(emulator)),
            },
            Err(failed) => (failed.error, failed.emulator.map(|emulator| *emulator)),
        };
        if self.halt(&id, emulator).await.is_ok() {
            self.set(Phase::Prepared(prepared));
        }
        Err(error)
    }

    /// Ends the sessions of a device and stops it, keeping its files.
    async fn stop_prepared(
        self: Arc<Self>,
        held: Box<Held>,
        prepared: Arc<Prepared>,
    ) -> Result<String, HostError> {
        let Held {
            lease,
            session,
            emulator,
            ..
        } = *held;
        end_session(&lease.id, &session).await;
        self.halt(&lease.id, Some(emulator)).await?;
        let mut prepared = prepared;
        // Publish the same successor a fresh caller saw after a crash. A
        // previous running token cannot collect or restart the stopped guest.
        let p = Arc::make_mut(&mut prepared);
        p.registration = std::mem::replace(&mut p.after_stop, uuid::Uuid::new_v4().to_string());
        let next = p.registration.clone();
        let current = p.files.current(&p.avd);
        self.set(Phase::Prepared(prepared));
        if !current {
            return Err(DeviceError::DeviceNotFound(lease.id).into());
        }
        Ok(next)
    }

    /// Stops `emulator`, when there is one. The host is stuck with it when that fails; otherwise
    /// the caller says where the host stands next.
    async fn halt(&self, id: &str, emulator: Option<Emulator>) -> Result<(), HostError> {
        let mut emulator = emulator;
        if let Some(running) = emulator.as_mut()
            && let Err(error) = running.stop(&self.world).await
        {
            self.set(Phase::Stuck(Box::new(Stuck {
                id: id.to_owned(),
                emulator,
                reason: error.to_string(),
            })));
            return Err(error);
        }
        Ok(())
    }

    fn spec(&self, request: &LeaseRequest) -> Result<AvdSpec, HostError> {
        let abi = host_abi().ok_or_else(|| {
            HostError::Setup("This machine's processor runs no Android image.".into())
        })?;
        let image = self.sdk.image(request.image.as_deref(), abi)?;
        let profile = Profile::named(&request.profile)?;
        check_hardware(request)?;
        Ok(AvdSpec {
            image,
            profile,
            memory_mb: request.memory_mb,
            cores: request.cores,
            gpu: request.gpu.unwrap_or_else(GpuMode::automatic),
            block_network: request.block_network,
        })
    }

    /// Makes the device, starts the emulator and waits for Android. On failure removes both
    /// (the host is then empty, or stuck) and says whether the emulator ended by itself while
    /// starting.
    async fn boot(
        self: &Arc<Self>,
        name: &str,
        spec: &AvdSpec,
    ) -> Result<Emulator, (HostError, bool)> {
        // Checked before the device is made and again before the emulator starts.
        if let Err(error) = self
            .check_admitted()
            .and_then(|()| (self.room)(spec.memory_mb))
        {
            self.set(Phase::Empty);
            return Err((error, false));
        }
        let avd = match avd::create(&self.world, name, spec) {
            Ok(avd) => avd,
            Err(error) => {
                let _ = self.clean_up(name, None).await;
                return Err((error, false));
            }
        };
        match self.launch(&avd, spec, None).await {
            Ok(emulator) => Ok(emulator),
            Err(failed) => {
                let left = failed.emulator.map(|emulator| *emulator);
                let _ = self.clean_up(name, left).await;
                Err((failed.error, failed.ended))
            }
        }
    }

    /// Starts the emulator of a device that exists and waits for Android. Changes no state and
    /// removes nothing: that is the caller's, also after a failure.
    async fn launch(
        &self,
        avd: &Avd,
        spec: &AvdSpec,
        files: Option<&AvdFiles>,
    ) -> Result<Emulator, Failed> {
        let folder = self.options.ports_folder.clone();
        let consoles = self.options.consoles.clone();
        let grpc = self.options.grpc;
        let ports = tokio::task::spawn_blocking(move || ports::reserve(&folder, consoles, grpc))
            .await
            .map_err(|error| HostError::Setup(error.to_string()))
            .and_then(|result| result)?;
        self.check_admitted()?;
        (self.room)(spec.memory_mb)?;
        // Reserving ports may have waited. Check immediately before launch,
        // including the fallback to software rendering.
        if files.is_some_and(|held| !held.current(avd)) {
            return Err(HostError::Device(DeviceError::DeviceNotFound(avd.name.clone())).into());
        }
        let mut emulator = Emulator::launch(
            &self.world,
            &self.sdk,
            avd,
            spec,
            ports,
            &self.options.start,
        )
        .await?;
        let mut booted = emulator
            .wait_for_boot(&self.client, &self.options.start, &self.retiring)
            .await;
        if booted.is_ok() {
            // Before the device has a session, is listed or is given to anyone.
            let every = self.options.start.heartbeat;
            booted = emulator.isolate(&self.client, every).await;
        }
        match booted {
            Ok(()) => Ok(emulator),
            Err(error) => Err(Failed {
                error,
                ended: emulator.has_exited(),
                emulator: Some(Box::new(emulator)),
            }),
        }
    }

    async fn open_session(
        &self,
        emulator: &Emulator,
        spec: &AvdSpec,
        registration: String,
    ) -> Result<(Lease, Arc<AndroidSession>, DeviceDescriptor), HostError> {
        let serial = emulator.serial();
        let release = self
            .client
            .shell(
                &serial,
                "getprop ro.build.version.release",
                Duration::from_secs(10),
            )
            .await
            .map(|output| output.output().trim().to_owned())
            .unwrap_or_default();
        let descriptor = descriptor(&emulator.avd_name, spec, &release);
        let dex = self.options.agent_dex.clone().or_else(reader::locate_dex);
        let session = AndroidSession::open_registered(
            SessionParts {
                descriptor: descriptor.clone(),
                adb: self.client.clone(),
                serial: serial.clone(),
                grpc_port: Some(emulator.grpc_port()),
                grpc_token: Some(emulator.grpc_token().await?),
                console_port: Some(emulator.console_port()),
                console_token: self.world.console_token(),
                touch_by_input: false,
                agent_dex: dex,
                gate: Gate::new(Some(emulator.verify()?)),
            },
            registration,
        )
        .await?;
        let lease = Lease {
            id: emulator.avd_name.clone(),
            image: spec.image.package(),
            profile: spec.profile.name,
            gpu: spec.gpu,
            os_version: release,
            renderer: renderer(&self.client, &serial).await,
            isolation: emulator.isolation(),
        };
        Ok((lease, Arc::new(session), descriptor))
    }

    /// Ends what `taken` holds and leaves the host empty, or stuck when that fails.
    async fn finish(self: Arc<Self>, taken: Phase) -> Result<(), HostError> {
        let (id, emulator) = match taken {
            Phase::Running(held) => {
                let Held {
                    lease,
                    session,
                    emulator,
                    ..
                } = *held;
                end_session(&lease.id, &session).await;
                (lease.id, Some(emulator))
            }
            Phase::Prepared(prepared) => (prepared.avd.name.clone(), None),
            Phase::Stuck(stuck) => (stuck.id, stuck.emulator),
            other => {
                self.set(other);
                return Ok(());
            }
        };
        self.clean_up(&id, emulator).await
    }

    /// Stops `emulator` (when given), then deletes the device once no process uses it. Leaves the
    /// host empty, or stuck with what is left when either fails.
    async fn clean_up(
        self: &Arc<Self>,
        id: &str,
        emulator: Option<Emulator>,
    ) -> Result<(), HostError> {
        // Its ports go with it.
        self.halt(id, emulator).await?;
        let inner = self.clone();
        let name = id.to_owned();
        let retired = tokio::task::spawn_blocking(move || inner.world.retire(&name).result)
            .await
            .unwrap_or_else(|error| Err(HostError::Setup(error.to_string())));
        if let Err(error) = retired {
            self.set(Phase::Stuck(Box::new(Stuck {
                id: id.to_owned(),
                emulator: None,
                reason: error.to_string(),
            })));
            return Err(error);
        }
        self.set(Phase::Empty);
        Ok(())
    }
}

/// Refuses hardware no device gets.
pub(crate) fn check_hardware(request: &LeaseRequest) -> Result<(), HostError> {
    if !(512..=65_536).contains(&request.memory_mb) {
        return Err(HostError::Setup("Memory is 512 to 65536 MB.".into()));
    }
    if !(1..=16).contains(&request.cores) {
        return Err(HostError::Setup("Cores are 1 to 16.".into()));
    }
    Ok(())
}

pub(crate) async fn end_session(id: &str, session: &AndroidSession) {
    if !session.end(DRAIN_TIME).await {
        eprintln!(
            "warning: Requests to {id} were still under way after {} s; stopping it anyway.",
            DRAIN_TIME.as_secs()
        );
    }
}

/// The row of a running device.
fn descriptor(id: &str, spec: &AvdSpec, release: &str) -> DeviceDescriptor {
    DeviceDescriptor {
        id: id.to_owned(),
        name: device_name(spec.profile.display_name, release),
        kind: DeviceKind::Emulator,
        platform: DevicePlatform::Android,
        os_version: release.to_owned(),
        model_name: spec.profile.display_name.into(),
        model_identifier: Some(spec.profile.device.into()),
        state: DeviceState::Booted,
        backend_id: BACKEND_ID.into(),
        unavailability_reason: None,
        simulator: SimulatorDetails::default(),
    }
}

/// "Pixel 5 (Android 15)", or the model alone when Android gave no version.
fn device_name(model: &str, release: &str) -> String {
    if release.is_empty() {
        model.to_owned()
    } else {
        format!("{model} (Android {release})")
    }
}

impl AndroidHost {
    /// Read the descriptor and the registration in a single turn under the phase lock.
    pub fn registered_device(&self) -> Option<(DeviceDescriptor, String)> {
        Some(match &mut *self.inner.phase() {
            // An emulator that ended by itself is listed as what it is: not running.
            Phase::Running(held) => {
                let ended = held.emulator.has_exited();
                match &held.prepared {
                    Some(p) if !p.files.current(&p.avd) => return None,
                    Some(prepared) if ended => (
                        prepared.row(DeviceState::Shutdown),
                        prepared.after_stop.clone(),
                    ),
                    _ => (
                        held.descriptor.clone(),
                        held.session.registration().to_owned(),
                    ),
                }
            }
            Phase::Prepared(p) if p.files.current(&p.avd) => {
                (p.descriptor.clone(), p.registration.clone())
            }
            Phase::Starting(Some(p)) if p.files.current(&p.avd) => {
                (p.row(DeviceState::Booting), p.registration.clone())
            }
            Phase::Stopping(p) => (p.row(DeviceState::ShuttingDown), String::new()),
            _ => return None,
        })
    }
}

#[async_trait]
impl DeviceBackend for AndroidHost {
    async fn devices(&self, _refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(self
            .registered_device()
            .map(|(device, _)| device)
            .into_iter()
            .collect())
    }

    /// A device that runs already stays as it is: a worker hands out devices it has started, and
    /// their holder may still ask for a boot.
    async fn boot(&self, id: &str) -> DeviceResult<()> {
        let selected = tether_core::device::expected_registration(id)?;
        if let Phase::Running(held) = &mut *self.inner.phase()
            && held.lease.id == id
            && !held.emulator.has_exited()
        {
            if selected
                .as_deref()
                .is_some_and(|token| token != held.session.registration())
                || held
                    .prepared
                    .as_ref()
                    .is_some_and(|p| !p.files.current(&p.avd))
            {
                return Err(DeviceError::DeviceNotFound(id.into()));
            }
            held.emulator.verify()?;
            return Ok(());
        }
        self.start_selected(id, selected.as_deref()).await?;
        Ok(())
    }

    /// Every start here is one without a saved state.
    async fn cold_boot(&self, id: &str) -> DeviceResult<()> {
        if let Some(token) = tether_core::device::expected_registration(id)? {
            self.start_selected(id, Some(&token)).await?;
        } else {
            self.power_on(id).await?;
        }
        Ok(())
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        let selected = tether_core::device::expected_registration(id)?;
        let next = self
            .stop_selected(id, selected.as_deref(), WhenRunning::Stop)
            .await?;
        if let Some(token) = selected {
            tether_core::device::stopped_registration(id, &token, next)?;
        }
        Ok(())
    }

    async fn device_registration(&self, id: &str) -> DeviceResult<Option<String>> {
        self.registered_device()
            .filter(|(row, _)| row.id == id)
            .map(|(_, token)| Some(token))
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))
    }

    async fn open_registered_session(
        &self,
        id: &str,
        registration: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        if let Phase::Running(held) = &mut *self.inner.phase()
            && held.lease.id == id
            && held.session.registration() == registration
            && !held.emulator.has_exited()
            && held
                .prepared
                .as_ref()
                .is_none_or(|p| p.files.current(&p.avd))
        {
            return Ok(held.session.clone());
        }
        Err(DeviceError::DeviceNotFound(id.into()))
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        match &*self.inner.phase() {
            Phase::Running(held) if held.lease.id == id => {
                Ok(held.session.clone() as Arc<dyn DeviceSession>)
            }
            _ => Err(DeviceError::DeviceNotFound(id.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::tests::fake_sdk_with_emulator;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// A host on a fake SDK whose emulator announces itself but never listens, so every start
    /// fails at the port proof after `limit`.
    fn host(folder: &std::path::Path, limit: Duration) -> AndroidHost {
        host_with_room(folder, limit, Box::new(|_| Ok(())))
    }

    fn host_with_room(folder: &std::path::Path, limit: Duration, room: RoomCheck) -> AndroidHost {
        let (world, recovery) = World::open(&folder.join("world")).unwrap();
        let sdk = fake_sdk_with_emulator(&folder.join("sdk"), &world.markers());
        let mut options = HostOptions::new(folder.join("world"));
        options.test_names = true;
        options.ports_folder = folder.join("ports");
        options.start.console_timeout = limit;
        let client = Adb::new(folder.join("no-adb.sock"));
        AndroidHost::assemble(world, sdk, client, None, options, recovery, room)
    }

    fn request() -> LeaseRequest {
        LeaseRequest {
            gpu: Some(GpuMode::Software),
            ..LeaseRequest::default()
        }
    }

    /// Asks until there is an answer, for at most ten seconds.
    async fn eventually<T>(what: &str, answer: impl Fn() -> Option<T>) -> T {
        for _ in 0..1000 {
            if let Some(answer) = answer() {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what} never happened");
    }

    async fn settled(host: &AndroidHost) -> HostState {
        for _ in 0..200 {
            let state = host.state();
            if !matches!(state, HostState::Starting | HostState::Ending) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the host never settled");
    }

    #[tokio::test]
    async fn a_reopened_worker_uses_a_new_identity_and_an_isolated_first_cold_boot() {
        let folder = tempfile::tempdir().unwrap();
        let open = || host(folder.path(), Duration::from_secs(2));
        let request = LeaseRequest {
            block_network: true,
            ..request()
        };
        let first = open();
        let home = first.inner.world.avd_home();
        let neighbor = home.join("Personal.avd");
        fs::create_dir(&neighbor).unwrap();
        let old = first.prepare(&request, None).await.unwrap().descriptor.id;
        let old_disk = home.join(format!("{old}.avd/userdata.img"));
        fs::write(&old_disk, "old holder").unwrap();
        drop(first);

        let next = open();
        assert_eq!(
            next.recovery().deleted.as_slice(),
            std::slice::from_ref(&old)
        );
        assert!(!old_disk.exists() && neighbor.is_dir());
        let restore: Fill = Box::new(|device| {
            fs::write(device.join("userdata.img"), "saved baseline").map_err(|e| e.to_string())
        });
        let device = next
            .prepare(&request, Some(restore))
            .await
            .unwrap()
            .descriptor
            .id;
        assert_ne!(device, old);
        assert!(next.cold_boot(&old).await.is_err());
        let running = next.inner.world.tmp().join("avd/running");
        let advertised = eventually("the fake emulator's command", || {
            fs::read_dir(&running).ok()?.flatten().find_map(|entry| {
                let ini = fs::read_to_string(entry.path()).ok()?;
                let args = ini.lines().find_map(|line| line.strip_prefix("cmdline="))?;
                args.contains(&device).then(|| args.to_owned())
            })
        });
        let (started, command) = tokio::join!(next.cold_boot(&device), advertised);
        assert!(command.contains("-no-snapshot"));
        assert!(command.ends_with(
            "-feature -WiFiPacketStream -wifi-user-mode-options restrict=on \
            -network-user-mode-options restrict=on -qemu -no-reboot"
        ));
        // The fake announces itself but never proves its ports, so a session is forbidden.
        assert!(
            started
                .unwrap_err()
                .to_string()
                .contains("did not prove its ports")
        );
        assert!(next.open_session(&device).await.is_err());
        assert_eq!(
            fs::read_to_string(home.join(format!("{device}.avd/userdata.img"))).unwrap(),
            "saved baseline"
        );
        next.shut_down().await.unwrap();
        assert!(next.inner.world.worker_avds().is_empty());
        assert!(neighbor.is_dir());
    }

    #[tokio::test]
    async fn a_caller_that_gives_up_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_millis(600));
        // The caller stops waiting while the emulator starts.
        let gave_up =
            tokio::time::timeout(Duration::from_millis(300), host.lease(&request())).await;
        assert!(gave_up.is_err());
        assert_eq!(host.state(), HostState::Starting);
        // The host's task finishes the failed start and cleans up after it.
        assert_eq!(settled(&host).await, HostState::Empty);
        assert!(host.inner.world.read_markers().is_empty());
        assert!(host.inner.world.worker_avds().is_empty());
    }

    #[tokio::test]
    async fn holds_one_emulator_and_admits_nothing_while_shutting_down() {
        let folder = tempfile::tempdir().unwrap();
        let host = Arc::new(host(folder.path(), Duration::from_secs(5)));
        let starting = {
            let host = host.clone();
            tokio::spawn(async move { host.lease(&request()).await })
        };
        eventually("the start", || {
            (host.state() == HostState::Starting).then_some(())
        })
        .await;
        let error = host.lease(&request()).await.unwrap_err().to_string();
        assert!(error.contains("already holds its one emulator"), "{error}");
        let error = host
            .prepare(&request(), None)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("already holds its one emulator"), "{error}");
        host.shut_down().await.unwrap();
        let error = starting.await.unwrap().unwrap_err().to_string();
        assert!(error.contains(RETIRING), "{error}");
        assert_eq!(host.state(), HostState::Empty);
        assert!(host.inner.world.worker_avds().is_empty());
        let error = host.lease(&request()).await.unwrap_err().to_string();
        assert_eq!(error, RETIRING);
    }

    #[tokio::test]
    async fn files_that_cannot_be_deleted_are_kept_until_a_release_succeeds() {
        let folder = tempfile::tempdir().unwrap();
        let host = Arc::new(host(folder.path(), Duration::from_millis(600)));
        let starting = {
            let host = host.clone();
            tokio::spawn(async move { host.lease(&request()).await })
        };
        // Once the device exists, make it impossible to delete.
        let avd_home = host.inner.world.avd_home();
        let device = eventually("the device", || {
            let name = host.inner.world.worker_avds().first()?.clone();
            let device = avd_home.join(format!("{name}.avd"));
            device.join("config.ini").exists().then_some(device)
        })
        .await;
        fs::set_permissions(&device, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(starting.await.unwrap().is_err());
        let HostState::Stuck { id, .. } = host.state() else {
            panic!("{:?}", host.state());
        };
        assert!(device.exists());
        // The process is gone, so its marker is too; the files wait for the release.
        assert!(host.inner.world.read_markers().is_empty());
        assert!(host.lease(&request()).await.is_err());
        fs::set_permissions(&device, fs::Permissions::from_mode(0o700)).unwrap();
        host.release(&id).await.unwrap();
        assert_eq!(host.state(), HostState::Empty);
        assert!(!device.exists());
    }

    #[tokio::test]
    async fn a_prepared_device_waits_shut_down_and_survives_a_start_that_fails() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_millis(300));
        let fill: Fill = Box::new(|device| {
            fs::write(device.join("userdata.img"), b"saved").map_err(|error| error.to_string())
        });
        let made = host.prepare(&request(), Some(fill)).await.unwrap();
        let id = made.descriptor.id.clone();
        assert_eq!(host.state(), HostState::Prepared { id: id.clone() });
        let (selected, token) = host.registered_device().unwrap();
        assert_eq!(selected, made.descriptor);
        assert!(!token.is_empty());
        assert!(matches!(
            host.start_selected(&id, Some("replaced")).await,
            Err(HostError::Device(DeviceError::DeviceNotFound(_)))
        ));
        let rows = host.devices(true).await.unwrap();
        assert_eq!(rows, vec![made.descriptor.clone()]);
        assert_eq!(rows[0].state, DeviceState::Shutdown);
        assert_eq!(rows[0].os_version, made.image.version());
        // Shutting down what is shut down changes nothing.
        host.power_off(&id).await.unwrap();
        let error = host.verify_running(&id).unwrap_err().to_string();
        assert!(error.contains("does not run"), "{error}");
        let saved = host
            .inner
            .world
            .avd_home()
            .join(format!("{id}.avd/userdata.img"));
        assert_eq!(fs::read(&saved).unwrap(), b"saved");
        // The fake emulator never opens its ports. The device keeps its files, and says so.
        let failing = async {
            let mut seen = Vec::new();
            while seen.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
                seen = host.devices(true).await.unwrap();
                seen.retain(|row| row.state == DeviceState::Booting);
            }
            assert_eq!(host.registered_device().unwrap().1, token);
            // Nobody else starts, stops or takes it meanwhile.
            assert!(host.power_on(&id).await.is_err());
            assert!(host.power_off(&id).await.is_err());
            seen
        };
        let (started, seen) = tokio::join!(host.boot(&id), failing);
        let error = started.unwrap_err().to_string();
        assert!(error.contains("did not prove its ports"), "{error}");
        assert_eq!(seen[0].id, id);
        assert_eq!(host.registered_device().unwrap().1, token);
        assert_eq!(host.state(), HostState::Prepared { id: id.clone() });
        assert_eq!(fs::read(&saved).unwrap(), b"saved");
        assert!(host.inner.world.read_markers().is_empty());
        assert!(matches!(
            host.power_on("Fleet-CI-other").await,
            Err(HostError::Device(DeviceError::DeviceNotFound(_)))
        ));
        host.release(&id).await.unwrap();
        assert_eq!(host.state(), HostState::Empty);
        assert!(host.inner.world.worker_avds().is_empty());
    }

    #[tokio::test]
    async fn a_device_that_runs_already_needs_no_boot() {
        running_device(false).await;
    }

    #[tokio::test]
    async fn the_caller_that_stops_an_emulator_receives_only_its_own_successor() {
        running_device(true).await;
    }

    async fn running_fake(
        host: &AndroidHost,
    ) -> (
        String,
        crate::process::ProcessIdentity,
        crate::fake_adb::FakeAdb,
    ) {
        let id = host.prepare(&request(), None).await.unwrap().descriptor.id;
        let prepared = match &*host.inner.phase() {
            Phase::Prepared(prepared) => prepared.clone(),
            _ => panic!("not prepared"),
        };
        let emulator = Emulator::launch(
            &host.inner.world,
            host.sdk(),
            &prepared.avd,
            &prepared.spec,
            crate::emulator::tests::ports(),
            &StartOptions::default(),
        )
        .await
        .unwrap();
        crate::emulator::tests::announced(&emulator).await;
        let process = emulator.verify().unwrap();
        let (session, adb) =
            crate::session::tests::session_with(|_| crate::fake_adb::Reply::ok(""), None, None)
                .await;
        host.inner.set(Phase::Running(Box::new(Held {
            lease: Lease {
                id: id.clone(),
                image: String::new(),
                profile: "phone",
                gpu: GpuMode::Software,
                os_version: "15".into(),
                renderer: None,
                isolation: emulator.isolation(),
            },
            session: Arc::new(session),
            descriptor: prepared.row(DeviceState::Booted),
            emulator,
            prepared: Some(prepared),
        })));
        (id, process, adb)
    }

    async fn running_device(replace: bool) {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_secs(1));
        let (id, process, _adb) = running_fake(&host).await;
        host.boot(&id).await.unwrap();
        assert!(process.is_alive());
        let error = host.cold_boot(&id).await.unwrap_err().to_string();
        assert!(error.contains("is not stopped"), "{error}");
        let running = host.registered_device().unwrap().1;
        assert!(
            tether_core::device::with_registration(&id, "other", host.shutdown(&id))
                .await
                .is_err()
        );
        assert!(process.is_alive());
        if replace {
            tether_core::device::with_registration(&id, &running, async {
                host.shutdown(&id).await.unwrap();
                let next = tether_core::device::expected_registration(&id)
                    .unwrap()
                    .unwrap();
                assert_ne!(next, running);
                assert_eq!(host.registered_device().unwrap().1, next);
                // Neither the cold boot of a restart nor the recovery boot
                // after an unsupported wipe may reach a replacement slot.
                {
                    let mut phase = host.inner.phase();
                    let Phase::Prepared(p) = &mut *phase else {
                        panic!("not prepared")
                    };
                    Arc::make_mut(p).registration = uuid::Uuid::new_v4().to_string();
                }
                assert!(matches!(
                    host.cold_boot(&id).await,
                    Err(DeviceError::DeviceNotFound(_))
                ));
                assert!(matches!(
                    host.boot(&id).await,
                    Err(DeviceError::DeviceNotFound(_))
                ));
                assert!(matches!(
                    host.shutdown(&id).await,
                    Err(DeviceError::DeviceNotFound(_))
                ));
            })
            .await;
        } else {
            host.power_off(&id).await.unwrap();
        }
        assert_ne!(host.registered_device().unwrap().1, running);
        assert!(matches!(
            host.start_selected(&id, Some(&running)).await,
            Err(HostError::Device(DeviceError::DeviceNotFound(_)))
        ));
        assert_eq!(host.state(), HostState::Prepared { id });
    }

    #[tokio::test]
    async fn fresh_power_calls_recover_a_stopped_guest_without_reviving_old_requests() {
        use tether_core::device::{DeviceRegistry, with_registration};
        use tether_core::host::{AgentClient, ApprovalDecision, FixedApprovals, NoObserver};
        use tether_core::tools::{ToolHost, ToolSession};

        for first in ["boot_device", "shutdown_device"] {
            let folder = tempfile::tempdir().unwrap();
            let host = Arc::new(host(folder.path(), Duration::from_millis(350)));
            let (id, _process, _adb) = running_fake(&host).await;
            let (started, old) = host.registered_device().unwrap();
            assert!(started.is_booted());
            let tools = Arc::new(ToolHost::new(
                DeviceRegistry::new(vec![host.clone()]),
                Arc::new(FixedApprovals(ApprovalDecision::Deny)),
                Arc::new(NoObserver),
            ));
            let cli = ToolSession::new(tools, AgentClient::new("Client"));
            let args = serde_json::json!({"device":id});
            let exit = host.inner.world.tmp().join("exit-emulator");
            fs::write(&exit, "").unwrap();
            eventually("the fake emulator to exit", || {
                host.crashed(&id).then_some(())
            })
            .await;
            fs::remove_file(exit).unwrap();
            let (row, next) = host.registered_device().unwrap();
            assert_eq!(row.state, DeviceState::Shutdown);
            assert_ne!(old, next);
            assert_eq!(host.registered_device().unwrap().1, next);
            for action in ["boot_device", "shutdown_device", "restart_device"] {
                let queued =
                    with_registration(&id, &old, cli.call(action, args.as_object().unwrap())).await;
                assert!(!queued.is_ok_and(|r| !r.is_error));
                assert!(host.crashed(&id));
            }
            for action in [first, "shutdown_device", "boot_device"] {
                let result = cli.call(action, args.as_object().unwrap()).await;
                if action == "boot_device" {
                    // The fake accepts a launch but never proves its ports.
                    assert!(
                        format!("{result:?}").contains("did not prove its ports"),
                        "{result:?}"
                    );
                } else {
                    assert!(result.is_ok_and(|r| !r.is_error));
                }
                assert!(!host.crashed(&id));
                assert_eq!(host.state(), HostState::Prepared { id: id.clone() });
                assert!(!next.is_empty());
                assert_eq!(host.registered_device().unwrap().1, next);
                assert!(
                    with_registration(&id, &old, host.shutdown(&id))
                        .await
                        .is_err()
                );
            }
            host.shut_down().await.unwrap();
        }
    }

    #[tokio::test]
    async fn the_same_registration_cannot_start_a_replaced_avd() {
        for redirect in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let host = host(folder.path(), Duration::from_secs(1));
            let id = host.prepare(&request(), None).await.unwrap().descriptor.id;
            let token = host.registered_device().unwrap().1;
            let home = host.inner.world.avd_home();
            if redirect {
                fs::write(home.join(format!("{id}.ini")), "path=other.avd\n").unwrap();
            } else {
                let avd = home.join(format!("{id}.avd"));
                fs::rename(&avd, home.join("old")).unwrap();
                fs::create_dir(&avd).unwrap();
            }
            tether_core::device::with_registration(&id, &token, async {
                assert!(matches!(
                    host.cold_boot(&id).await,
                    Err(DeviceError::DeviceNotFound(_))
                ));
                assert!(matches!(
                    host.boot(&id).await,
                    Err(DeviceError::DeviceNotFound(_))
                ));
            })
            .await;
            assert_eq!(host.state(), HostState::Prepared { id: id.clone() });
            let file = home.join(format!("{id}.avd/userdata.img"));
            fs::write(&file, "keep").unwrap();
            let pointer = home.join(format!("{id}.ini"));
            let expected = fs::read(&pointer).unwrap();
            let stopped = host.shut_down().await;
            assert_eq!(fs::read(&file).unwrap(), b"keep");
            assert_eq!(fs::read(&pointer).unwrap(), expected);
            assert!(stopped.is_err());
            drop(host);
            for _ in 0..2 {
                let (_world, recovery) = World::open(&folder.path().join("world")).unwrap();
                assert_eq!(recovery.kept.as_slice(), std::slice::from_ref(&id));
                assert!(recovery.deleted.is_empty());
                assert_eq!(fs::read(&file).unwrap(), b"keep");
                assert_eq!(fs::read(&pointer).unwrap(), expected);
            }
        }
    }

    #[tokio::test]
    async fn a_replacement_after_exit_is_never_reclaimed_as_the_stopped_guest() {
        use tether_core::device::with_registration;

        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_secs(1));
        let (id, process, _adb) = running_fake(&host).await;
        let running = host.registered_device().unwrap().1;
        fs::write(host.inner.world.tmp().join("exit-emulator"), "").unwrap();
        eventually("the fake emulator to exit", || {
            host.crashed(&id).then_some(())
        })
        .await;
        let stopped = host.registered_device().unwrap().1;
        let home = host.inner.world.avd_home();
        let avd = home.join(format!("{id}.avd"));
        let original = home.join("original");
        fs::rename(&avd, &original).unwrap();
        fs::create_dir(&avd).unwrap();
        let saved = avd.join("userdata.img");
        fs::write(&saved, "replacement").unwrap();
        assert!(host.registered_device().is_none());
        for token in [running, stopped] {
            assert!(
                with_registration(&id, &token, host.boot(&id))
                    .await
                    .is_err()
            );
            assert!(
                with_registration(&id, &token, host.shutdown(&id))
                    .await
                    .is_err()
            );
            assert!(host.open_registered_session(&id, &token).await.is_err());
        }
        assert!(host.release(&id).await.is_err());
        assert!(host.shut_down().await.is_err());
        assert!(!process.is_alive());
        assert_eq!(fs::read(&saved).unwrap(), b"replacement");
        drop(host);
        let root = folder.path().join("world");
        {
            let (_world, recovery) = World::open(&root).unwrap();
            assert_eq!(recovery.kept.as_slice(), std::slice::from_ref(&id));
            assert_eq!(fs::read(&saved).unwrap(), b"replacement");
        }
        // Putting the original back permits recovery, including after a failed release.
        let replacement = home.join("replacement");
        fs::rename(&avd, &replacement).unwrap();
        fs::rename(&original, &avd).unwrap();
        let (_world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.deleted, [id]);
        assert!(!avd.exists());
        assert_eq!(
            fs::read(replacement.join("userdata.img")).unwrap(),
            b"replacement"
        );
    }

    #[tokio::test]
    async fn crash_recovery_never_guesses_a_recorded_avd_from_its_name() {
        for fault in ["pointer", "missing-proof", "damaged-proof", "swap"] {
            let folder = tempfile::tempdir().unwrap();
            let host = host(folder.path(), Duration::from_secs(1));
            let id = host.prepare(&request(), None).await.unwrap().descriptor.id;
            let home = host.inner.world.avd_home();
            let proof = host
                .inner
                .world
                .home()
                .join(format!(".tether-avd-{id}/identity"));
            let avd = home.join(format!("{id}.avd"));
            let pointer = avd.with_extension("ini");
            drop(host); // Abrupt exit, without a release attempt.
            match fault {
                "missing-proof" => fs::remove_file(proof).unwrap(),
                "damaged-proof" => fs::write(proof, "{}").unwrap(),
                "pointer" => {
                    let copy = home.join("copy");
                    fs::copy(&pointer, &copy).unwrap();
                    fs::rename(copy, &pointer).unwrap();
                }
                _ => {
                    fs::rename(&avd, home.join("original")).unwrap();
                    fs::create_dir(&avd).unwrap();
                }
            }
            let saved = avd.join("userdata.img");
            fs::write(&saved, "keep").unwrap();
            let (world, recovery) = World::open(&folder.path().join("world")).unwrap();
            assert_eq!(
                recovery.kept.as_slice(),
                std::slice::from_ref(&id),
                "{fault}"
            );
            assert!(world.delete_avd(&id).is_err());
            assert!(pointer.is_file());
            assert_eq!(fs::read(&saved).unwrap(), b"keep");
        }
    }

    #[tokio::test]
    async fn losing_the_entire_record_never_turns_a_replacement_into_a_legacy_avd() {
        lost_owner(Loss::Record).await;
    }

    #[tokio::test]
    async fn replacing_the_private_home_never_turns_a_replacement_into_a_legacy_avd() {
        lost_owner(Loss::Home).await;
    }

    #[tokio::test]
    async fn losing_home_and_run_keeps_a_replacement_through_repeated_recovery() {
        lost_owner(Loss::HomeAndRun).await;
    }

    #[tokio::test]
    async fn the_earlier_runtime_marker_still_requires_the_missing_proof() {
        lost_owner(Loss::EarlierHome).await;
    }

    enum Loss {
        Record,
        Home,
        HomeAndRun,
        EarlierHome,
    }

    async fn lost_owner(loss: Loss) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("world");
        let host = host(folder.path(), Duration::from_secs(1));
        let id = host.prepare(&request(), None).await.unwrap().descriptor.id;
        let home = host.inner.world.home();
        let run = host.inner.world.run();
        let avd = host.inner.world.avd_home().join(format!("{id}.avd"));
        let pointer = avd.with_extension("ini");
        let original_pointer = fs::read(&pointer).unwrap();
        drop(host);
        fs::rename(&avd, folder.path().join("original")).unwrap();
        fs::create_dir(&avd).unwrap();
        let saved = avd.join("userdata.img");
        fs::write(&saved, "keep").unwrap();
        let marker = format!(".tether-requires-owner-{id}");
        let mut required = root.join(&marker);
        match loss {
            Loss::EarlierHome => {
                let earlier = run.join(marker);
                fs::rename(&required, &earlier).unwrap();
                required = earlier;
                fs::remove_dir_all(home).unwrap();
            }
            Loss::Record => fs::remove_dir_all(home.join(format!(".tether-avd-{id}"))).unwrap(),
            Loss::Home => {
                fs::rename(&home, folder.path().join("original-home")).unwrap();
                crate::world::private_folder(&home).unwrap();
            }
            Loss::HomeAndRun => {
                fs::remove_dir_all(home).unwrap();
                fs::remove_dir_all(run).unwrap();
            }
        }
        for _ in 0..2 {
            let (world, recovery) = World::open(&root).unwrap();
            assert!(recovery.deleted.is_empty());
            assert_eq!(recovery.kept.as_slice(), std::slice::from_ref(&id));
            assert!(world.retire(&id).result.is_err());
            assert!(world.delete_avd(&id).is_err());
            assert!(required.is_file());
            assert_eq!(fs::read(&pointer).unwrap(), original_pointer);
            assert_eq!(fs::read(&saved).unwrap(), b"keep");
        }
    }

    #[tokio::test]
    async fn recovery_forgets_the_requirement_only_after_retiring_the_original() {
        for version in ["durable", "runtime", "identity-only"] {
            let folder = tempfile::tempdir().unwrap();
            let host = host(folder.path(), Duration::from_secs(1));
            let id = host.prepare(&request(), None).await.unwrap().descriptor.id;
            let root = folder.path().join("world");
            let marker = format!(".tether-requires-owner-{id}");
            let required = root.join(&marker);
            let earlier = host.inner.world.run().join(&marker);
            let proof = host.inner.world.home().join(format!(".tether-avd-{id}"));
            assert!(required.is_file() && proof.is_dir() && !earlier.exists());
            drop(host);
            match version {
                "runtime" => fs::rename(&required, &earlier).unwrap(),
                "identity-only" => fs::remove_file(&required).unwrap(),
                _ => {}
            }
            let (world, recovery) = World::open(&root).unwrap();
            assert_eq!(recovery.deleted, [id]);
            assert!(world.worker_avds().is_empty());
            assert!(!required.exists() && !earlier.exists() && !proof.exists());
        }
    }

    #[test]
    fn recovery_still_retires_an_original_fleet_avd_with_or_without_a_process_marker() {
        use crate::world::{Marker, MarkerKind};

        for marked in [true, false] {
            let folder = tempfile::tempdir().unwrap();
            let host = host(folder.path(), Duration::from_secs(1));
            let world = &host.inner.world;
            let id = avd::new_name(true);
            // The original Fleet writer creates this exact config and pointer.
            let avd = avd::create(world, &id, &host.inner.spec(&request()).unwrap()).unwrap();
            if marked {
                let marker = Marker::new(MarkerKind::Emulator, &id, &host.sdk().emulator_folder());
                world.write_marker(&marker).unwrap();
            }
            drop(host);
            let (world, recovery) = World::open(&folder.path().join("world")).unwrap();
            assert!(recovery.kept.is_empty());
            assert_eq!(recovery.deleted, [id]);
            assert!(world.read_markers().is_empty());
            assert!(!avd.folder.exists() && !avd.folder.with_extension("ini").exists());
        }
    }

    #[tokio::test]
    async fn a_device_that_cannot_be_filled_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_secs(1));
        let fill: Fill = Box::new(|device| {
            fs::write(device.join("half"), b"x").unwrap();
            Err("The saved device changed.".into())
        });
        let error = host
            .prepare(&request(), Some(fill))
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(error, "The saved device changed.");
        assert_eq!(host.state(), HostState::Empty);
        assert!(host.inner.world.worker_avds().is_empty());
        // A prepared device goes when the host shuts down.
        host.prepare(&request(), None).await.unwrap();
        host.shut_down().await.unwrap();
        assert_eq!(host.state(), HostState::Empty);
        assert!(host.inner.world.worker_avds().is_empty());
    }

    #[tokio::test]
    async fn a_release_waits_for_a_device_that_shuts_down_and_then_deletes_it() {
        let folder = tempfile::tempdir().unwrap();
        let host = Arc::new(host(folder.path(), Duration::from_secs(1)));
        let made = host.prepare(&request(), None).await.unwrap();
        let id = made.descriptor.id;
        let prepared = match &*host.inner.phase() {
            Phase::Prepared(prepared) => prepared.clone(),
            _ => panic!("the device is prepared"),
        };
        host.inner.set(Phase::Stopping(prepared.clone()));
        let rows = host.devices(true).await.unwrap();
        assert_eq!(rows[0].state, DeviceState::ShuttingDown);
        let release = tokio::spawn({
            let (host, id) = (host.clone(), id.clone());
            async move { host.release(&id).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!release.is_finished());
        host.inner.set(Phase::Prepared(prepared));
        release.await.unwrap().unwrap();
        assert!(host.inner.world.worker_avds().is_empty());
    }

    /// Answers "no room" from the `nth` question on (counted from 0).
    fn full_from(nth: usize) -> (RoomCheck, Arc<std::sync::atomic::AtomicUsize>) {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let check: RoomCheck = Box::new(move |memory_mb| {
            assert_eq!(memory_mb, 2048);
            if count.fetch_add(1, Ordering::AcqRel) >= nth {
                Err(HostError::Setup("no room".into()))
            } else {
                Ok(())
            }
        });
        (check, asked)
    }

    #[tokio::test]
    async fn a_machine_without_room_starts_nothing() {
        // Refused before the device is made, and again just before the emulator would start.
        for nth in [0, 1] {
            let folder = tempfile::tempdir().unwrap();
            let (room, asked) = full_from(nth);
            let host = host_with_room(folder.path(), Duration::from_secs(2), room);
            let error = host.lease(&request()).await.unwrap_err().to_string();
            assert_eq!(error, "no room");
            assert_eq!(asked.load(Ordering::Acquire), nth + 1);
            assert_eq!(host.state(), HostState::Empty);
            assert!(host.inner.world.worker_avds().is_empty());
            // No emulator ran: it would have left its log.
            assert!(!host.inner.world.logs().join("emulator.log").exists());
        }
    }

    #[tokio::test]
    async fn a_start_that_panics_leaves_the_host_usable() {
        let folder = tempfile::tempdir().unwrap();
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let room: RoomCheck = Box::new(move |_| {
            assert!(
                asked.fetch_add(1, Ordering::AcqRel) != 1,
                "a defect after the device was made"
            );
            Ok(())
        });
        let host = host_with_room(folder.path(), Duration::from_millis(200), room);
        let error = host.lease(&request()).await.unwrap_err().to_string();
        assert!(error.contains("The start failed"), "{error}");
        assert_eq!(host.state(), HostState::Empty);
        assert!(host.inner.world.worker_avds().is_empty());
        // The next lease is admitted (and fails at the fake's ports, as every one here).
        let error = host.lease(&request()).await.unwrap_err().to_string();
        assert!(error.contains("did not prove its ports"), "{error}");
    }

    #[tokio::test]
    async fn a_second_release_waits_for_the_first() {
        let folder = tempfile::tempdir().unwrap();
        let host = Arc::new(host(folder.path(), Duration::from_secs(2)));
        let id = avd::new_name(true);
        let end = |outcome: Phase| {
            let (host, id) = (host.clone(), id.clone());
            async move {
                host.inner.set(Phase::Ending(id.clone()));
                let second = tokio::spawn({
                    let (host, id) = (host.clone(), id.clone());
                    async move { host.release(&id).await }
                });
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert!(!second.is_finished(), "answered before the device was gone");
                host.inner.set(outcome);
                second.await.unwrap()
            }
        };
        end(Phase::Empty).await.unwrap();
        let stuck = Stuck {
            id: id.clone(),
            emulator: None,
            reason: "The emulator did not stop.".into(),
        };
        let error = end(Phase::Stuck(Box::new(stuck)))
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(error, "The emulator did not stop.");
        assert!(matches!(
            host.release("Fleet-CI-other").await,
            Err(HostError::Device(DeviceError::DeviceNotFound(_)))
        ));
    }

    #[tokio::test]
    async fn dropping_the_host_gives_up_a_start_under_way() {
        let folder = tempfile::tempdir().unwrap();
        let host = Arc::new(host(folder.path(), Duration::from_secs(60)));
        let inner = host.inner.clone();
        // Give up once the emulator's process runs, so the start is past making the device.
        let wanted = request();
        tokio::select! {
            _ = host.lease(&wanted) => panic!("the start ended"),
            _ = eventually("the emulator's process", || {
                let markers = inner.world.read_markers();
                markers.iter().any(|marker| marker.process.is_some()).then_some(())
            }) => {}
        }
        assert!(matches!(*inner.phase(), Phase::Starting(None)));
        drop(host);
        let started = std::time::Instant::now();
        while !matches!(*inner.phase(), Phase::Empty) {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the start went on"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(inner.world.worker_avds().is_empty());
    }

    #[tokio::test]
    async fn a_device_another_process_uses_keeps_its_files() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_millis(500));
        let name = avd::new_name(true);
        // Bash itself: `/bin/sh` on macOS turns into it just after it starts, and for a moment
        // nobody can read its arguments.
        let mut user = std::process::Command::new("/bin/bash")
            .args(["-c", "sleep 30; :", "sh", "-avd", &name])
            .spawn()
            .unwrap();
        while crate::process::ProcessIdentity::of(user.id() as i32)
            .is_none_or(|process| process.argument("-avd") != Some(name.as_str()))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let named = LeaseRequest {
            name: Some(name.clone()),
            ..request()
        };
        assert!(host.lease(&named).await.is_err());
        assert!(
            matches!(host.state(), HostState::Stuck { .. }),
            "{:?}",
            host.state()
        );
        assert_eq!(host.inner.world.worker_avds(), vec![name.clone()]);
        user.kill().unwrap();
        user.wait().unwrap();
        host.release(&name).await.unwrap();
        assert!(host.inner.world.worker_avds().is_empty());
    }

    #[tokio::test]
    async fn a_gpu_the_machine_cannot_drive_is_followed_by_the_cpu() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_secs(2));
        // The fake ends at once with `-gpu host`; with the CPU it runs until the port proof.
        let automatic = LeaseRequest::default();
        let error = host.lease(&automatic).await.unwrap_err().to_string();
        assert!(error.contains("did not prove its ports"), "{error}");
        let hardware = LeaseRequest {
            gpu: Some(GpuMode::Hardware),
            ..LeaseRequest::default()
        };
        let error = host.lease(&hardware).await.unwrap_err().to_string();
        assert!(error.contains("stopped while starting"), "{error}");
        assert_eq!(host.state(), HostState::Empty);
    }

    #[test]
    fn a_device_without_a_version_is_named_by_its_model() {
        assert_eq!(device_name("Pixel 5", "15"), "Pixel 5 (Android 15)");
        assert_eq!(device_name("Pixel 5", ""), "Pixel 5");
    }
}
