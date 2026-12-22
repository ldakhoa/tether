//! The Android host: one private world, one private adb server and exactly one emulator, for
//! one lease. After the lease the worker closes the folder and its process ends.
//!
//! A lease makes a new virtual device from an installed system image and a device model,
//! starts it without window, sound or saved state, waits until Android answers and draws, and
//! opens a session on it. Releasing it ends the session, stops the emulator and deletes the
//! device. Starting and stopping run in tasks the host owns, so a caller that gives up halfway
//! never leaves a half-started emulator or half-deleted files behind: the task finishes, and the
//! host's state says where it stands. The machine must have room for the emulator, checked before
//! the device is made and again before the emulator starts. Nothing here names a host path: the device is known by the
//! worker's own AVD name.

use std::ops::RangeInclusive;
use std::path::PathBuf;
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
use crate::avd::{self, AvdSpec, GpuMode, Profile};
use crate::capacity::Room;
use crate::emulator::{Emulator, RETIRING, StartOptions, renderer};
use crate::gate::Gate;
use crate::ports;
use crate::reader;
use crate::sdk::{Sdk, host_abi};
use crate::session::{AndroidSession, SessionParts};
use crate::world::{Recovery, World, is_worker_avd_name};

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
    /// `phone`, `pixel-9`, `small-phone` or `tablet`.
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
}

/// Where the host stands.
#[derive(Debug, Clone, PartialEq)]
pub enum HostState {
    /// No emulator; a lease can start one.
    Empty,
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

struct Held {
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
    Starting,
    Running(Box<Held>),
    /// The id of the device that is being stopped and deleted.
    Ending(String),
    Stuck(Box<Stuck>),
}

/// Refuses when the machine has no room for an emulator with this much memory (in MiB).
type RoomCheck = Box<dyn Fn(u32) -> Result<(), HostError> + Send + Sync>;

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
            Phase::Starting => HostState::Starting,
            Phase::Running(held) => HostState::Running(held.lease.clone()),
            Phase::Ending(_) => HostState::Ending,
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
        let name = match &request.name {
            Some(name) if is_worker_avd_name(name) => name.clone(),
            Some(name) => {
                return Err(HostError::Setup(format!(
                    "{name} is not a name a worker gives a virtual device."
                )));
            }
            None => avd::new_name(self.inner.options.test_names),
        };
        self.inner.begin()?;
        let start = self.inner.clone().start(name.clone(), request.clone());
        self.inner.own(name, "start", start).await
    }

    /// The lease running now.
    pub fn lease_now(&self) -> Option<Lease> {
        match &*self.inner.phase() {
            Phase::Running(held) => Some(held.lease.clone()),
            _ => None,
        }
    }

    /// Ends the lease: no request of its session passes any more, the host waits a bounded
    /// time for those under way, stops the emulator and deletes the device. When the stop or
    /// the deletion fails the host keeps them (state [`HostState::Stuck`]) and a later call
    /// tries again.
    pub async fn release(&self, id: &str) -> Result<(), HostError> {
        let taken = {
            let mut phase = self.inner.phase();
            let ours = match &*phase {
                Phase::Running(held) => held.lease.id == id,
                Phase::Stuck(stuck) => stuck.id == id,
                Phase::Ending(ending) => ending == id,
                _ => false,
            };
            if !ours {
                return Err(DeviceError::DeviceNotFound(id.into()).into());
            }
            match &*phase {
                Phase::Ending(_) => None,
                _ => Some(std::mem::replace(&mut *phase, Phase::Ending(id.to_owned()))),
            }
        };
        let Some(taken) = taken else {
            // Another caller's release: its outcome is this one's too.
            return self.inner.ended(id).await;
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
                Phase::Running(held) => Some(held.lease.id.clone()),
                Phase::Stuck(stuck) => Some(stuck.id.clone()),
                Phase::Starting | Phase::Ending(_) => None,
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
        result
    }
}

impl Inner {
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
        *phase = Phase::Starting;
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
        match self.open_session(&emulator, &spec).await {
            Ok((lease, session, descriptor)) => {
                let held = Held {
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

    fn spec(&self, request: &LeaseRequest) -> Result<AvdSpec, HostError> {
        let abi = host_abi().ok_or_else(|| {
            HostError::Setup("This machine's processor runs no Android image.".into())
        })?;
        let image = self.sdk.image(request.image.as_deref(), abi)?;
        let profile = Profile::named(&request.profile)?;
        if !(512..=65_536).contains(&request.memory_mb) {
            return Err(HostError::Setup("Memory is 512 to 65536 MB.".into()));
        }
        if !(1..=16).contains(&request.cores) {
            return Err(HostError::Setup("Cores are 1 to 16.".into()));
        }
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
        let folder = self.options.ports_folder.clone();
        let consoles = self.options.consoles.clone();
        let grpc = self.options.grpc;
        let ports = tokio::task::spawn_blocking(move || ports::reserve(&folder, consoles, grpc))
            .await
            .map_err(|error| HostError::Setup(error.to_string()))
            .and_then(|result| result);
        let ports = match ports {
            Ok(ports) => ports,
            Err(error) => {
                let _ = self.clean_up(name, None).await;
                return Err((error, false));
            }
        };
        if let Err(error) = self
            .check_admitted()
            .and_then(|()| (self.room)(spec.memory_mb))
        {
            let _ = self.clean_up(name, None).await;
            return Err((error, false));
        }
        let mut emulator = match Emulator::launch(
            &self.world,
            &self.sdk,
            &avd,
            spec,
            ports,
            &self.options.start,
        )
        .await
        {
            Ok(emulator) => emulator,
            Err(error) => {
                let _ = self.clean_up(name, None).await;
                return Err((error, false));
            }
        };
        match emulator
            .wait_for_boot(&self.client, &self.options.start, &self.retiring)
            .await
        {
            Ok(()) => Ok(emulator),
            Err(error) => {
                let ended = emulator.has_exited();
                let _ = self.clean_up(name, Some(emulator)).await;
                Err((error, ended))
            }
        }
    }

    async fn open_session(
        &self,
        emulator: &Emulator,
        spec: &AvdSpec,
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
        let descriptor = DeviceDescriptor {
            id: emulator.avd_name.clone(),
            name: device_name(spec.profile.display_name, &release),
            kind: DeviceKind::Emulator,
            platform: DevicePlatform::Android,
            os_version: release.clone(),
            model_name: spec.profile.display_name.into(),
            model_identifier: Some(spec.profile.device.into()),
            state: DeviceState::Booted,
            backend_id: BACKEND_ID.into(),
            unavailability_reason: None,
            simulator: SimulatorDetails::default(),
        };
        let dex = self.options.agent_dex.clone().or_else(reader::locate_dex);
        let session = AndroidSession::open(SessionParts {
            descriptor: descriptor.clone(),
            adb: self.client.clone(),
            serial: serial.clone(),
            grpc_port: Some(emulator.grpc_port()),
            grpc_token: Some(emulator.grpc_token().await?),
            console_port: Some(emulator.console_port()),
            console_token: self.world.console_token(),
            agent_dex: dex,
            gate: Gate::new(Some(emulator.verify()?)),
        })
        .await?;
        let lease = Lease {
            id: emulator.avd_name.clone(),
            image: spec.image.package(),
            profile: spec.profile.name,
            gpu: spec.gpu,
            os_version: release,
            renderer: renderer(&self.client, &serial).await,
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
                if !session.end(DRAIN_TIME).await {
                    eprintln!(
                        "warning: Requests to {} were still under way after {} s; stopping it anyway.",
                        lease.id,
                        DRAIN_TIME.as_secs()
                    );
                }
                (lease.id, Some(emulator))
            }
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
        // Stopped: its ports go with it.
        drop(emulator);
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

/// "Pixel 5 (Android 15)", or the model alone when Android gave no version.
fn device_name(model: &str, release: &str) -> String {
    if release.is_empty() {
        model.to_owned()
    } else {
        format!("{model} (Android {release})")
    }
}

#[async_trait]
impl DeviceBackend for AndroidHost {
    async fn devices(&self, _refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(match &*self.inner.phase() {
            Phase::Running(held) => vec![held.descriptor.clone()],
            _ => Vec::new(),
        })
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
    async fn a_caller_that_gives_up_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(folder.path(), Duration::from_secs(2));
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
        let host = Arc::new(host(folder.path(), Duration::from_secs(2)));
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
        let _ = tokio::time::timeout(Duration::from_millis(500), host.lease(&request())).await;
        assert!(matches!(*inner.phase(), Phase::Starting));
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
        let mut user = std::process::Command::new("/bin/sh")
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
