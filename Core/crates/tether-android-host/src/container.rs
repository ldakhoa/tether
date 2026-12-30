//! Android as a container on this machine's engine, in place of an emulator: for a Linux machine
//! without KVM, and for an ARM one, for which there is no emulator. The host has one private world
//! like [`crate::AndroidHost`], and one container for one lease.
//!
//! **What holds an app in.** Android's own init needs a privileged container, and root in one is
//! root on the machine. So nothing in this Android may become root: its `su` is covered, its adb
//! daemon refuses `adb root`, that daemon serves the key of this worker alone, and the dialog in
//! which somebody could accept another key is turned off. A device where one of these does not
//! hold is not offered. The kernel is the machine's own, which an emulator's is not: a fault in it
//! is a way out, so the guide asks for a machine that can be spared.
//!
//! **What Android leaves alone.** Android takes the machine for its phone. It opens the tracing of
//! the kernel to every app, loosens the kernel's settings, sets the clock, and offers apps the
//! keyboards and USB devices it finds. So there is no `/sys/kernel` in the container, and
//! [`first_steps`] and [`without_rights`] change what its init does before anything else runs.
//!
//! No port of the container is published. The worker's adb server connects to a port of this
//! process, which passes each connection to the daemon through the engine. The container has a
//! network of its own, which leads to no other device and not to the machine's loopback.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Seek, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::{DeviceBackend, DeviceSession};
use tether_core::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceResult, DeviceState,
    SimulatorDetails,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep};

use crate::HostError;
use crate::adb::{Adb, AdbServer};
use crate::avd::{self, GpuMode, Profile};
use crate::capacity::{Room, free_disk_at};
use crate::emulator::{RETIRING, StartOptions, home_shows, renderer, screen_draws};
use crate::engine::{ASK, About, Engine, Refused, engine_binder};
use crate::gate::Gate;
use crate::host::{BACKEND_ID, LeaseRequest, Made, RoomCheck, check_hardware, end_session};
use crate::reader;
use crate::sdk::{Sdk, SystemImage, host_abi, is_executable};
use crate::session::{AndroidSession, SessionParts};
use crate::world::{Recovery, World, is_worker_avd_name};

mod storage;

pub use storage::{DISK_VARIABLE, valid_reserve};

/// What the `image` of a [`LeaseRequest`] begins with when it names a container image.
pub const IMAGE_PREFIX: &str = "container/";
/// The memory of a container that asks for none, in MiB. Android takes 1 to 1.3 GB of it.
pub const USUAL_MEMORY_MB: u32 = 3072;
/// In the device's folder of a device that is a container. Written before the container is made,
/// so that whoever finds the folder after a crash removes both.
const RECORD: &str = "container";
// A new record must have an ID file. If that file goes missing after a crash,
// it must not silently fall back to the marker-only rules of older workers.
const WITH_ID: &[u8] = b"2\n";
/// The ID returned by the engine. The original record is also read by older supervisors.
const CONTAINER_ID: &str = "container-id";
const PENDING: &[u8] = b"pending\n";
/// On everything the engine keeps for a worker.
const LABEL: &str = "dev.tether.fleet.device=1";
const DEVICE_LABEL: &str = "dev.tether.fleet.device";
/// The tag of a [`SystemImage`] that is a container.
const TAG: &str = "container";
/// How long the engine may take to make, start, stop or delete one container.
const WORK: Duration = Duration::from_secs(90);
/// The worker's adb server opens one connection to a device; a few may overlap when it does so
/// again.
const CONNECTIONS: usize = 4;

/// Where Android's adb daemon looks for the keys it serves.
const KEYS: &str = "/data/misc/adb/adb_keys";
/// Where an image keeps what Android's init does, since Android 11.
const INIT: &str = "/system/etc/init/hw";
/// The settings and controls of the machine that Android's init writes to or gives to others.
const SETTINGS: [&str; 14] = [
    "/proc/sys/kernel",
    "/proc/sys/vm",
    "/proc/sys/fs",
    "/proc/sys/dev",
    "/proc/sys/debug",
    "/proc/sysrq-trigger",
    "/sys/power",
    "/sys/module",
    "/sys/firmware",
    "/sys/devices",
    "/sys/class",
    "/sys/bus",
    "/sys/fs/ext4",
    "/sys/fs/f2fs",
];
/// Where the kernel keeps the block devices it makes up. Android needs to write here to those it
/// mounts its packages from, the loop devices.
const BLOCKS: &str = "/sys/devices/virtual/block";
/// Two settings without which Android does not start when it cannot write them, each with what it
/// reads there first. It gets a file of its own in their place.
const PRETENDED: [(&str, &str); 2] = [
    ("/proc/sys/kernel/unprivileged_bpf_disabled", "2"),
    ("/proc/sys/vm/mmap_rnd_bits", "24"),
];
/// Keyboards and mice, sound, graphics cards and USB devices of the machine.
const HARDWARE: [&str; 4] = ["/dev/input", "/dev/snd", "/dev/dri", "/dev/bus"];
/// What Android's services and apps may do at most: everything but to set the clock, to load
/// modules into the kernel and to reach the hardware past it (`SYS_TIME`, `SYS_MODULE`,
/// `SYS_RAWIO`).
const RIGHTS: &str = "CHOWN DAC_OVERRIDE DAC_READ_SEARCH FOWNER FSETID KILL SETGID SETUID SETPCAP \
     LINUX_IMMUTABLE NET_BIND_SERVICE NET_BROADCAST NET_ADMIN NET_RAW IPC_LOCK IPC_OWNER \
     SYS_CHROOT SYS_PTRACE SYS_PACCT SYS_ADMIN SYS_BOOT SYS_NICE SYS_RESOURCE SYS_TTY_CONFIG \
     MKNOD LEASE AUDIT_WRITE AUDIT_CONTROL SETFCAP MAC_OVERRIDE MAC_ADMIN SYSLOG WAKE_ALARM \
     BLOCK_SUSPEND AUDIT_READ PERFMON BPF CHECKPOINT_RESTORE";

/// Run as root in the started container; fails unless Android keeps to what it was given.
///
/// First it turns off the dialog that asks whoever sees the screen to accept a new key for adb. An
/// app may connect to the daemon on the container's own loopback, and an agent that taps "Allow"
/// would give that app a shell. Then it looks at the settings and the hardware, as init and as the
/// system's services see them, and at the three rights that [`RIGHTS`] leaves out.
fn closing() -> String {
    format!(
        "PATH=/system/bin; set -e
pm disable com.android.systemui/.usb.UsbDebuggingActivity
pm disable com.android.systemui/.usb.UsbDebuggingSecondaryUserActivity || true
server=$(pidof system_server)
for root in /proc/1/root /proc/$server/root; do
for place in {settings}; do [ ! -w $root$place ]; done
for place in {hardware}; do [ -z \"$(ls -A $root$place)\" ]; done
done
rights=$(grep CapPrm: /proc/$server/status)
rights=${{rights#*:?????????}}
[ ${{#rights}} -eq 8 ]
[ $((0x$rights & 0x2030000)) -eq 0 ]",
        settings = SETTINGS.join(" "),
        hardware = HARDWARE.join(" "),
    )
}
/// Who a shell over adb is, whether the daemon wants a key and refuses root, whether `su` gives it,
/// and how many ways there are to the tracing and debugging of the machine's kernel.
const WHO: &str = "echo \"$(id -u) $(getprop ro.adb.secure) $(getprop ro.debuggable) \
     $(su 0 id -u 2>/dev/null || echo none) \
     $(grep -cE ' (tracefs|debugfs) ' /proc/mounts)\"";
/// The one good answer to [`WHO`].
const CLOSED: &str = "2000 1 0 none 0";

/// The image a request names, when it names a container.
pub fn image_of(request: Option<&str>) -> Option<&str> {
    request?.strip_prefix(IMAGE_PREFIX)
}

/// How a host is set up.
#[derive(Debug, Clone)]
pub struct ContainerOptions {
    /// The worker's private folder (absolute). Created 0700 when missing.
    pub root: PathBuf,
    /// The container image, by its digest.
    pub image: String,
    /// The UI tree reader; looked up beside the executable when `None`.
    pub agent_dex: Option<PathBuf>,
    /// Gives devices the `TetherTest-` names test runs on a shared machine must use.
    pub test_names: bool,
    pub start: StartOptions,
}

/// Finds adb: the one of the Android SDK, when there is one, else the one of the system.
pub fn find_adb() -> Result<PathBuf, HostError> {
    let sdk = Sdk::usual_root().map(|root| root.join("platform-tools/adb"));
    let system = ["/usr/bin/adb", "/usr/local/bin/adb"].map(PathBuf::from);
    sdk.into_iter()
        .chain(system)
        .find(|program| is_executable(program))
        // The marker of the server names the folder its program really is in.
        .and_then(|program| program.canonicalize().ok())
        .ok_or_else(|| {
            HostError::Setup(
                "There is no adb on this machine. Install the package adb, or the Android SDK's \
                 platform-tools and set ANDROID_HOME."
                    .into(),
            )
        })
}

/// Whether this machine can run `image`: an engine on this machine, binder in its kernel, and the
/// image, for this processor. Nothing is downloaded.
pub async fn check(engine: &Engine, image: &str) -> Result<(), HostError> {
    check_with_reserve(engine, image, storage::DEFAULT_BYTES).await
}

async fn check_with_reserve(engine: &Engine, image: &str, bytes: u64) -> Result<(), HostError> {
    let engine = engine.local().await?;
    let about = check_image(&engine, image).await?;
    storage::check(&engine, &about.root, bytes, None, free_disk_at).await
}

async fn check_image(engine: &Engine, image: &str) -> Result<About, HostError> {
    let about = engine.about().await?;
    if engine_binder(&about) == Some(false) {
        return Err(HostError::Setup(
            "The kernel has no binder, which Android needs. Load it with sudo modprobe \
             binder_linux; on Ubuntu it may be in the package linux-modules-extra-$(uname -r)."
                .into(),
        ));
    }
    let format = ["--format", "{{.Architecture}}"];
    let found = engine
        .call(&["image", "inspect", format[0], format[1], image], ASK)
        .await?;
    let architecture = match found {
        Ok(architecture) => architecture,
        Err(Refused::Missing) => {
            return Err(HostError::Setup(format!(
                "The container engine does not have the image. Get it with docker pull {image}."
            )));
        }
        Err(Refused::Said(words)) => {
            return Err(HostError::Setup(format!(
                "The container engine refused: {words}"
            )));
        }
    };
    if abi(&architecture).is_none_or(|abi| Some(abi) != host_abi()) {
        return Err(HostError::Setup(format!(
            "The image is for {architecture} processors, and this machine has another one."
        )));
    }
    Ok(about)
}

/// What is wrong with this machine for running `images`, one sentence each. For `worker check`; not
/// for an async thread.
pub fn problems(images: &[String]) -> Vec<String> {
    problems_with_reserve(images, None)
}

/// The same checks with the per-device reserve from the workers file.
pub fn problems_with_reserve(images: &[String], bytes: Option<u64>) -> Vec<String> {
    let bytes = bytes.unwrap_or(storage::DEFAULT_BYTES);
    let images = images.to_vec();
    let look = async move {
        let mut problems = Vec::new();
        problems.extend(find_adb().err().map(|error| error.to_string()));
        match Engine::find() {
            Err(error) => problems.push(error.to_string()),
            Ok(engine) => {
                for image in images {
                    let error = check_with_reserve(&engine, &image, bytes).await.err();
                    problems.extend(error.map(|error| error.to_string()));
                }
            }
        }
        problems.dedup();
        problems
    };
    blocking(look).unwrap_or_else(|error| vec![error.to_string()])
}

/// Runs `work` to its end on a thread of its own, for a caller without a runtime.
fn blocking<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T, HostError> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        Ok(runtime.block_on(work))
    })
    .join()
    .unwrap_or_else(|_| Err(HostError::Setup("The worker failed.".into())))
}

/// Android's name for a processor as an image names it.
fn abi(architecture: &str) -> Option<&'static str> {
    match architecture {
        "amd64" => Some("x86_64"),
        "arm64" => Some("arm64-v8a"),
        _ => None,
    }
}

/// The device this host made.
#[derive(Debug)]
struct Device {
    name: String,
    /// Docker's full immutable ID. The name identifies the guest to Fleet.
    container: String,
    memory_mb: u32,
    /// The row of the device while it is shut down.
    descriptor: DeviceDescriptor,
}

impl Device {
    fn identity(&self) -> Identity {
        Identity::Created(self.container.clone())
    }

    fn row(&self, state: DeviceState) -> DeviceDescriptor {
        DeviceDescriptor {
            state,
            ..self.descriptor.clone()
        }
    }
}

/// What belongs to a container that runs. The tasks end with it.
struct Running {
    session: Arc<AndroidSession>,
    serial: String,
    ended: Arc<AtomicBool>,
    tasks: Tasks,
}

/// Tasks that end when this is dropped.
#[derive(Default)]
struct Tasks(Vec<JoinHandle<()>>);

impl Drop for Tasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// Where the host stands. Only the holder of [`Inner::work`] moves it.
enum Stand {
    Empty,
    /// It has its files and does not run.
    Off(Arc<Device>),
    Starting(Arc<Device>),
    Running(Arc<Device>, Box<Running>),
    Stopping(Arc<Device>),
    /// The container of this name could not be deleted, or not be made as a whole.
    Left(String, Identity),
}

/// The private record of one worker container, used to bind recovery to an inspection.
/// This alone does not authorize removal. The engine still has to confirm ownership.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Identity {
    /// Older workers recorded only the marker and the generated guest name.
    Legacy,
    /// Creation did not return a usable ID. Only absent containers are safe here.
    Pending,
    /// The full container ID returned by the engine.
    Created(String),
}

struct Capacity {
    room: RoomCheck,
    available: fn(&Path) -> Option<u64>,
    root: PathBuf,
    bytes: u64,
}

struct Inner {
    world: World,
    engine: Engine,
    client: Adb,
    options: ContainerOptions,
    capacity: Capacity,
    stand: Mutex<Stand>,
    /// One start, stop or deletion at a time.
    work: tokio::sync::Mutex<()>,
    /// Set once shutting down began: nothing more is admitted.
    retiring: AtomicBool,
}

/// The host of one container. Hold one per worker folder; a second on the same folder fails with
/// [`HostError::Busy`]. [`ContainerHost::shut_down`] deletes the device. One that was only dropped
/// is deleted when the folder is opened again.
pub struct ContainerHost {
    inner: Arc<Inner>,
    adb: tokio::sync::Mutex<Option<AdbServer>>,
    recovery: Recovery,
}

impl ContainerHost {
    /// Checks the machine, locks the folder, deletes what a crashed worker left behind and starts
    /// the private adb server.
    pub async fn open(options: ContainerOptions) -> Result<Self, HostError> {
        let bytes = storage::reserve(std::env::var_os(DISK_VARIABLE).as_deref())?;
        let engine = Engine::find()?.local().await?;
        let about = check_image(&engine, &options.image).await?;
        let program = find_adb()?;
        let root = options.root.clone();
        let (world, recovery) = tokio::task::spawn_blocking(move || World::open(&root))
            .await
            .map_err(|error| HostError::Setup(error.to_string()))??;
        // A crashed worker's own volume has to go before accounting for the next one.
        storage::check(&engine, &about.root, bytes, None, free_disk_at).await?;
        let server = AdbServer::start(&world, &program).await?;
        let client = server.client();
        let devices = world.avd_home();
        let room: RoomCheck = Box::new(move |memory_mb| Room::now(&devices).check(memory_mb));
        Ok(Self::assemble(
            world,
            engine,
            client,
            Some(server),
            options,
            recovery,
            Capacity {
                room,
                available: free_disk_at,
                root: about.root,
                bytes,
            },
        ))
    }

    fn assemble(
        world: World,
        engine: Engine,
        client: Adb,
        server: Option<AdbServer>,
        options: ContainerOptions,
        recovery: Recovery,
        capacity: Capacity,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                world,
                engine,
                client,
                options,
                capacity,
                stand: Mutex::new(Stand::Empty),
                work: tokio::sync::Mutex::default(),
                retiring: AtomicBool::new(false),
            }),
            adb: tokio::sync::Mutex::new(server),
            recovery,
        }
    }

    /// What recovery found when the folder was opened.
    pub fn recovery(&self) -> &Recovery {
        &self.recovery
    }

    /// Whether nothing of a device is left.
    pub fn is_empty(&self) -> bool {
        matches!(*self.inner.stand(), Stand::Empty)
    }

    /// Whether this machine has room for `request`; changes nothing.
    pub fn check(&self, request: &LeaseRequest) -> Result<(), HostError> {
        self.inner.admitted()?;
        self.inner.profile(request)?;
        (self.inner.capacity.room)(request.memory_mb)
    }

    /// Makes the host's one device and leaves it shut down. When it cannot be made, nothing of it
    /// stays, or the host is not empty and [`ContainerHost::shut_down`] tries to delete it again.
    pub async fn prepare(&self, request: &LeaseRequest) -> Result<Made, HostError> {
        let (inner, request) = (self.inner.clone(), request.clone());
        owned(async move { inner.make(&request).await }).await
    }

    /// Starts the device and returns once it can be used. A start that fails leaves it shut down.
    pub async fn power_on(&self, id: &str) -> Result<(), HostError> {
        let (inner, id) = (self.inner.clone(), id.to_owned());
        owned(async move { inner.power_on(&id).await }).await
    }

    /// Ends the session of the device and shuts it down; its data stays.
    pub async fn power_off(&self, id: &str) -> Result<(), HostError> {
        let (inner, id) = (self.inner.clone(), id.to_owned());
        owned(async move {
            let _work = inner.work.lock().await;
            inner.stop(&id).await
        })
        .await
    }

    /// Whether the device runs.
    pub fn runs(&self, id: &str) -> bool {
        matches!(&*self.inner.stand(), Stand::Running(device, running)
            if device.name == id && !running.ended.load(Ordering::SeqCst))
    }

    /// True only for a started device whose container has ended by itself.
    pub fn crashed(&self, id: &str) -> bool {
        matches!(&*self.inner.stand(), Stand::Running(device, running)
            if device.name == id && running.ended.load(Ordering::SeqCst))
    }

    /// Whether the device is shut down and can start.
    pub fn is_off(&self, id: &str) -> bool {
        self.crashed(id) || matches!(&*self.inner.stand(), Stand::Off(device) if device.name == id)
    }

    /// The session of the device, with what it draws with, while it runs.
    pub fn session(&self, id: &str) -> Option<Arc<AndroidSession>> {
        match &*self.inner.stand() {
            Stand::Running(device, running) if device.name == id => Some(running.session.clone()),
            _ => None,
        }
    }

    /// What the device `id` says it draws with.
    pub async fn renderer(&self, id: &str) -> Option<String> {
        let serial = match &*self.inner.stand() {
            Stand::Running(device, running) if device.name == id => running.serial.clone(),
            _ => return None,
        };
        renderer(&self.inner.client, &serial).await
    }

    /// Admits nothing more, deletes the device (a start under way gives up) and stops the adb
    /// server. The folder stays locked until the host is dropped.
    pub async fn shut_down(&self) -> Result<(), HostError> {
        self.inner.retiring.store(true, Ordering::Release);
        let inner = self.inner.clone();
        let deleted = owned(async move { inner.delete().await }).await;
        if let Some(server) = self.adb.lock().await.take() {
            server.stop(&self.inner.world).await;
        }
        deleted
    }
}

impl Drop for ContainerHost {
    fn drop(&mut self) {
        // A start under way runs in a task of its own: without this it would finish the boot.
        self.inner.retiring.store(true, Ordering::Release);
    }
}

/// Runs `work` in a task of its own, so that a caller that gives up never leaves half of it.
async fn owned<T: Send + 'static>(
    work: impl Future<Output = Result<T, HostError>> + Send + 'static,
) -> Result<T, HostError> {
    tokio::spawn(work)
        .await
        .map_err(|error| HostError::Setup(format!("The worker failed: {error}")))?
}

impl Inner {
    fn stand(&self) -> std::sync::MutexGuard<'_, Stand> {
        self.stand
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn set(&self, stand: Stand) -> Stand {
        std::mem::replace(&mut *self.stand(), stand)
    }

    fn admitted(&self) -> Result<(), HostError> {
        if self.retiring.load(Ordering::Acquire) {
            return Err(HostError::Setup(RETIRING.into()));
        }
        Ok(())
    }

    fn profile(&self, request: &LeaseRequest) -> Result<Profile, HostError> {
        check_hardware(request)?;
        if request.gpu == Some(GpuMode::Hardware) {
            return Err(HostError::Setup(
                "Android in a container draws in software. Leave the GPU mode out.".into(),
            ));
        }
        Profile::named(&request.profile)
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.world.avd_home().join(format!("{name}.avd"))
    }

    async fn make(&self, request: &LeaseRequest) -> Result<Made, HostError> {
        let _work = self.work.lock().await;
        self.admitted()?;
        if !matches!(*self.stand(), Stand::Empty) {
            return Err(HostError::Setup(
                "This host already holds its one device.".into(),
            ));
        }
        let profile = self.profile(request)?;
        (self.capacity.room)(request.memory_mb)?;
        let name = avd::new_name(self.options.test_names);
        // From here the device is the host's to delete.
        self.set(Stand::Left(name.clone(), Identity::Pending));
        let made = match self.create(&name, &profile, request).await {
            Ok(made) => self.admitted().map(|()| made),
            Err(error) => Err(error),
        };
        match made {
            Ok((image, container)) => {
                let descriptor = descriptor(&name, &profile, &image.version());
                self.set(Stand::Off(Arc::new(Device {
                    name,
                    container,
                    memory_mb: request.memory_mb,
                    descriptor: descriptor.clone(),
                })));
                Ok(Made {
                    descriptor,
                    image,
                    gpu: GpuMode::Software,
                })
            }
            Err(error) => {
                let _ = self.remove().await;
                Err(error)
            }
        }
    }

    /// Makes the folder, the network, the volume and the container, and reads from the image what
    /// Android it is.
    async fn create(
        &self,
        name: &str,
        profile: &Profile,
        request: &LeaseRequest,
    ) -> Result<(SystemImage, String), HostError> {
        let folder = self.folder(name);
        let mut identity = record(&folder)?;
        if !request.block_network {
            let network = ["network", "create", "--label", LABEL, name];
            self.engine.run(&network, WORK).await?;
        }
        let claim = format!("{}={}", storage::CLAIM, self.capacity.bytes);
        let volume = [
            "volume", "create", "--label", LABEL, "--label", &claim, name,
        ];
        self.engine.run(&volume, WORK).await?;
        self.check_volume(name).await?;
        let arguments = arguments(name, &self.options.image, profile, request);
        let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
        let id = self.engine.run(&arguments, WORK).await?;
        if !valid_id(&id) {
            return Err(unverified());
        }
        self.set(Stand::Left(name.to_owned(), Identity::Created(id.clone())));
        identity.rewind()?;
        writeln!(identity, "{id}")?;
        identity.sync_all()?;
        self.verify(name, &id).await?;

        self.change_init(&id).await?;
        // Android gives the folders their owners as it starts.
        let keys = self.keys().await?;
        let misc = self.world.tmp().join("misc");
        readable(&misc.join("adb"), &keys)?;
        let to = format!("{id}:/data/");
        let copied = self
            .engine
            .run(&["cp", &misc.to_string_lossy(), &to], WORK)
            .await;
        let _ = fs::remove_dir_all(&misc);
        copied?;

        let properties = folder.join("build.prop");
        let from = format!("{id}:/system/build.prop");
        self.engine
            .run(&["cp", &from, &properties.to_string_lossy()], WORK)
            .await?;
        let image = system_image(folder, &fs::read_to_string(properties)?).ok_or_else(|| {
            HostError::Setup("The image does not say which Android it holds.".into())
        })?;
        Ok((image, id))
    }

    /// The worker's record and the engine must both agree with the ID we kept at creation.
    async fn verify(&self, name: &str, id: &str) -> Result<(), HostError> {
        let expected = Identity::Created(id.to_owned());
        if recorded(&self.folder(name))?.as_ref() != Some(&expected)
            || owned_container(&self.engine, name, &expected)
                .await?
                .is_none()
        {
            return Err(unverified());
        }
        Ok(())
    }

    /// Changes what Android's init does, in the container alone.
    async fn change_init(&self, name: &str) -> Result<(), HostError> {
        let (image, own) = (self.world.tmp().join("init"), self.world.tmp().join("hw"));
        let clear = || [&image, &own].map(|folder| fs::remove_dir_all(folder).ok());
        clear();
        let work = async {
            let from = format!("{name}:{INIT}");
            let to = image.to_string_lossy();
            match self.engine.call(&["cp", &from, &to], WORK).await? {
                Ok(_) => {}
                Err(Refused::Missing) => return Err(unknown_init()),
                Err(Refused::Said(words)) => {
                    return Err(HostError::Setup(format!(
                        "The container engine refused: {words}"
                    )));
                }
            }
            changed_init(&image, &own)?;
            let to = format!("{name}:{}", INIT.trim_end_matches("hw"));
            self.engine
                .run(&["cp", &own.to_string_lossy(), &to], WORK)
                .await
        };
        let changed = work.await;
        clear();
        changed.map(drop)
    }

    /// The public half of the key the worker's adb server made for itself.
    async fn keys(&self) -> Result<Vec<u8>, HostError> {
        let file = self.world.user_home().join("adbkey.pub");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match fs::read(&file) {
                Ok(key) if !key.is_empty() => return Ok(key),
                _ if Instant::now() >= deadline => {
                    return Err(HostError::Setup("adb made no key for this worker.".into()));
                }
                _ => sleep(Duration::from_millis(100)).await,
            }
        }
    }

    async fn check_volume(&self, name: &str) -> Result<(), HostError> {
        storage::check(
            &self.engine,
            &self.capacity.root,
            self.capacity.bytes,
            Some(name),
            self.capacity.available,
        )
        .await
    }

    async fn power_on(&self, id: &str) -> Result<(), HostError> {
        let _work = self.work.lock().await;
        let crashed = matches!(&*self.stand(), Stand::Running(device, running)
            if device.name == id && running.ended.load(Ordering::SeqCst));
        if crashed {
            self.stop(id).await?;
        }
        self.admitted()?;
        let device = match &*self.stand() {
            Stand::Off(device) if device.name == id => device.clone(),
            Stand::Running(device, _) if device.name == id => {
                return Err(HostError::Setup("The device is not stopped.".into()));
            }
            _ => return Err(DeviceError::DeviceNotFound(id.into()).into()),
        };
        (self.capacity.room)(device.memory_mb)?;
        self.check_volume(id).await?;
        self.verify(id, &device.container).await?;
        self.admitted()?;
        self.set(Stand::Starting(device.clone()));
        match self.boot(&device).await {
            Ok(running) => {
                self.set(Stand::Running(device, Box::new(running)));
                Ok(())
            }
            Err(error) => {
                let killed = self.kill(&device).await;
                self.set(match killed {
                    Ok(()) => Stand::Off(device),
                    Err(_) => Stand::Left(device.name.clone(), device.identity()),
                });
                Err(error)
            }
        }
    }

    /// Starts the container, waits for Android, closes it and opens a session.
    async fn boot(&self, device: &Device) -> Result<Running, HostError> {
        let id = &device.container;
        self.engine.run(&["start", id], WORK).await?;
        let mut tasks = Tasks::default();
        let ended = Arc::new(AtomicBool::new(false));
        tasks.0.push(tokio::spawn({
            let (engine, id, ended) = (self.engine.clone(), id.clone(), ended.clone());
            async move {
                until_ended(&engine, &id).await;
                ended.store(true, Ordering::SeqCst);
            }
        }));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let serial = format!("127.0.0.1:{}", listener.local_addr()?.port());
        tasks.0.push(tokio::spawn(relay(
            listener,
            self.engine.clone(),
            id.clone(),
        )));
        self.until_booted(&serial, &ended).await?;
        self.close(id, &serial).await?;
        let dex = self.options.agent_dex.clone().or_else(reader::locate_dex);
        let session = AndroidSession::open(SessionParts {
            descriptor: device.row(DeviceState::Booted),
            adb: self.client.clone(),
            serial: serial.clone(),
            grpc_port: None,
            grpc_token: None,
            console_port: None,
            console_token: None,
            touch_by_input: true,
            agent_dex: dex,
            gate: Gate::new(None),
        })
        .await?;
        Ok(Running {
            session: Arc::new(session),
            serial,
            ended,
            tasks,
        })
    }

    async fn until_booted(&self, serial: &str, ended: &AtomicBool) -> Result<(), HostError> {
        let deadline = Instant::now() + self.options.start.boot_timeout;
        let mut missing = "adb does not list it";
        loop {
            if ended.load(Ordering::SeqCst) {
                return Err(HostError::Setup(
                    "Android stopped while it started in the container.".into(),
                ));
            }
            if Instant::now() >= deadline {
                return Err(HostError::TimedOut(format!(
                    "Android to start in the container: {missing}"
                )));
            }
            self.admitted()?;
            let devices = self.client.devices().await.unwrap_or_default();
            match devices.iter().find(|(name, _)| name == serial) {
                Some((_, state)) if state == "device" => {
                    let question = "getprop sys.boot_completed";
                    let booted = self
                        .client
                        .shell(serial, question, Duration::from_secs(5))
                        .await
                        .is_ok_and(|output| output.output().trim() == "1");
                    missing = if !booted {
                        "Android has not finished booting"
                    } else if let Err(missing) = home_shows(&self.client, serial).await {
                        missing
                    } else if !screen_draws(&self.client, serial).await {
                        "its screen shows nothing"
                    } else {
                        return Ok(());
                    };
                }
                known => {
                    if known.is_some() {
                        missing = "adb cannot use it yet";
                        // The daemon was not up when the server first asked.
                        self.forget(serial).await;
                    }
                    let _ = self.client.host(&format!("host:connect:{serial}")).await;
                }
            }
            sleep(Duration::from_millis(500)).await;
        }
    }

    /// Takes away the ways to root, or says that the device is not offered.
    async fn close(&self, name: &str, serial: &str) -> Result<(), HostError> {
        let closing = closing();
        let shell = ["exec", name, "/system/bin/sh", "-c", &closing];
        let closed = self.engine.call(&shell, ASK).await?;
        let who = self.client.shell(serial, WHO, ASK).await?;
        if closed.is_ok() && who.output().trim() == CLOSED {
            return Ok(());
        }
        Err(HostError::Setup(
            "An app could become root in this image, and so on this machine, or the image \
             changes the machine it runs on. The device is not offered. Use an image whose Android takes ro.adb.secure and \
             ro.debuggable from its start."
                .into(),
        ))
    }

    async fn forget(&self, serial: &str) {
        let _ = self.client.host(&format!("host:disconnect:{serial}")).await;
    }

    /// Ends the session and the container of `id`. The caller has [`Inner::work`].
    async fn stop(&self, id: &str) -> Result<(), HostError> {
        let device = match &*self.stand() {
            Stand::Off(device) if device.name == id => return Ok(()),
            Stand::Running(device, _) if device.name == id => device.clone(),
            _ => return Err(DeviceError::DeviceNotFound(id.into()).into()),
        };
        if let Stand::Running(_, running) = self.set(Stand::Stopping(device.clone())) {
            end_session(id, &running.session).await;
            self.forget(&running.serial).await;
            drop(running.tasks);
        }
        let killed = self.kill(&device).await;
        self.set(match killed {
            Ok(()) => Stand::Off(device),
            Err(_) => Stand::Left(id.to_owned(), device.identity()),
        });
        killed
    }

    /// Ends a container that may have ended. Android's init takes no request to end from the
    /// engine; what it wrote is with the kernel already.
    async fn kill(&self, device: &Device) -> Result<(), HostError> {
        self.verify(&device.name, &device.container).await?;
        let _ = self.engine.call(&["kill", &device.container], WORK).await?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while running(&self.engine, &device.container).await? {
            if Instant::now() >= deadline {
                return Err(HostError::TimedOut("the container to stop".into()));
            }
            sleep(Duration::from_millis(200)).await;
        }
        Ok(())
    }

    async fn delete(&self) -> Result<(), HostError> {
        let _work = self.work.lock().await;
        self.remove().await
    }

    /// The caller holds the work lock. A failed removal retains the original ID for retry.
    async fn remove(&self) -> Result<(), HostError> {
        let (name, identity) = match &*self.stand() {
            Stand::Empty => return Ok(()),
            Stand::Off(device)
            | Stand::Starting(device)
            | Stand::Running(device, _)
            | Stand::Stopping(device) => (device.name.clone(), device.identity()),
            Stand::Left(name, identity) => (name.clone(), identity.clone()),
        };
        if let Stand::Running(_, running) = self.set(Stand::Left(name.clone(), identity.clone())) {
            end_session(&name, &running.session).await;
            self.forget(&running.serial).await;
        }
        let folder = self.folder(&name);
        remove(&self.engine, &name, &folder, &identity).await?;
        require_record(&folder, &identity)?;
        self.world.delete_avd(&name)?;
        self.set(Stand::Empty);
        Ok(())
    }
}

/// Makes the folder of a device that is a container and says so in it, on disk before the engine
/// is asked for anything.
fn record(folder: &Path) -> Result<fs::File, HostError> {
    DirBuilder::new().mode(0o700).create(folder)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(folder.join(RECORD))?;
    file.write_all(WITH_ID)?;
    file.sync_all()?;
    let mut identity = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(folder.join(CONTAINER_ID))?;
    identity.write_all(PENDING)?;
    identity.sync_all()?;
    fs::File::open(folder)?.sync_all()?;
    if let Some(parent) = folder.parent() {
        fs::File::open(parent)?.sync_all()?;
    }
    Ok(identity)
}

/// Puts the public keys into `folder` so that Android can read them, whatever this process's
/// umask is.
fn readable(folder: &Path, keys: &[u8]) -> Result<(), HostError> {
    fs::create_dir_all(folder)?;
    let file = folder.join("adb_keys");
    fs::write(&file, keys)?;
    let folders = [folder, folder.parent().unwrap_or(folder)];
    for folder in folders {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    }
    fs::set_permissions(file, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

fn unknown_init() -> HostError {
    HostError::Setup(
        "The image starts Android in a way this worker does not know. Use one with Android 11 or \
         later."
            .into(),
    )
}

/// What Android's init does before anything of its own. `files` are the files the engine put into
/// the container, which it gives the owner they have on this machine. `blocks` are the block devices
/// in [`BLOCKS`] that are none of Android's business.
fn first_steps(files: &[String], blocks: &[String]) -> String {
    let mut steps = vec!["on early-init".to_owned()];
    for file in files {
        steps.push(format!("chown root root {file}"));
    }
    let closed = |steps: &mut Vec<String>, place: &str| {
        // Android's services see other mounts than its init. Theirs get a mount as it is made, but
        // not that it becomes read-only later, so it is mounted again once it is.
        steps.push(format!("mount none {place} {place} bind"));
        steps.push(format!("mount none none {place} remount bind ro"));
        steps.push(format!("mount none {place} {place} bind"));
    };
    steps.push("mkdir /dev/.blocks".into());
    steps.push(format!("mount none {BLOCKS} /dev/.blocks bind"));
    for place in SETTINGS {
        closed(&mut steps, place);
    }
    steps.push(format!("mount none /dev/.blocks {BLOCKS} bind"));
    for block in blocks {
        closed(&mut steps, &format!("{BLOCKS}/{block}"));
    }
    for (place, value) in PRETENDED {
        let own = format!("/dev/.{}", place.rsplit('/').next().unwrap_or_default());
        steps.push(format!("write {own} {value}"));
        steps.push(format!("mount none {own} {place} bind"));
    }
    for place in HARDWARE {
        steps.push(format!("mkdir {place} 0755 root root"));
        steps.push(format!("mount tmpfs tmpfs {place} ro mode=755,size=4k"));
    }
    steps.join("\n    ") + "\n\n"
}

/// The block devices of this machine in [`BLOCKS`], such as the memory it swaps to, without the loop
/// devices.
fn blocks() -> Vec<String> {
    fs::read_dir(BLOCKS)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("loop") && !name.contains(char::is_whitespace))
        .collect()
}

/// `service`, one of the files that start Android's services and apps, with [`RIGHTS`] for them.
/// `None` when it starts none.
fn without_rights(service: &str) -> Option<String> {
    let mut found = false;
    let mut lines = String::new();
    for line in service.lines() {
        lines.push_str(line);
        lines.push('\n');
        if line.starts_with("service zygote") {
            found = true;
            lines.push_str(&format!("    capabilities {RIGHTS}\n"));
        }
    }
    found.then_some(lines)
}

/// Writes into `own` the files of the image's folder `image` that have to change.
fn changed_init(image: &Path, own: &Path) -> Result<(), HostError> {
    let mut changed = Vec::new();
    for entry in fs::read_dir(image)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // A link would lead out of the folder.
        if name.starts_with("init.zygote") && entry.file_type()?.is_file() {
            let service = without_rights(&fs::read_to_string(entry.path())?);
            changed.extend(service.map(|service| (name, service)));
        }
    }
    let main = image.join("init.rc");
    if changed.is_empty() || !fs::symlink_metadata(&main).is_ok_and(|file| file.is_file()) {
        return Err(unknown_init());
    }
    let mut files = vec![INIT.to_owned(), format!("{INIT}/init.rc"), KEYS.to_owned()];
    files.extend(changed.iter().map(|(name, _)| format!("{INIT}/{name}")));
    // The kernel keeps one store of crashes, and Android would take over the machine's.
    let rest = fs::read_to_string(main)?
        .lines()
        .filter(|line| !line.trim_start().starts_with("mount pstore "))
        .fold(String::new(), |rest, line| rest + line + "\n");
    changed.push(("init.rc".into(), first_steps(&files, &blocks()) + &rest));
    fs::create_dir_all(own)?;
    fs::set_permissions(own, fs::Permissions::from_mode(0o755))?;
    for (name, text) in changed {
        let file = own.join(name);
        fs::write(&file, text)?;
        fs::set_permissions(file, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

/// How the container is made. Nothing is pulled: the operator chose the image and has it.
fn arguments(name: &str, image: &str, profile: &Profile, request: &LeaseRequest) -> Vec<String> {
    let memory = format!("{}m", request.memory_mb);
    let cores = request.cores.to_string();
    let volume = format!("{name}:/data");
    let network = if request.block_network { "none" } else { name };
    [
        "create",
        "--name",
        name,
        "--label",
        LABEL,
        "--pull",
        "never",
        "--privileged",
        "--network",
        network,
        "--hostname",
        "android",
        "--cpus",
        &cores,
        "--memory",
        &memory,
        "--memory-swap",
        &memory,
        "--pids-limit",
        "8192",
        "--restart",
        "no",
        "--log-driver",
        "none",
        "--volume",
        &volume,
        // An image for development lets a shell become root with it.
        "--mount",
        "type=bind,src=/dev/null,dst=/system/xbin/su",
        // Android's init mounts the machine's tracefs here and lets everybody write to it, on the
        // machine as well. In a folder that cannot hold it, it goes on without.
        "--tmpfs",
        "/sys/kernel:ro,size=4k,mode=755",
        image,
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([
        format!("androidboot.redroid_width={}", profile.width),
        format!("androidboot.redroid_height={}", profile.height),
        format!("androidboot.redroid_dpi={}", profile.density),
        "androidboot.redroid_gpu_mode=guest".into(),
        "androidboot.use_memfd=true".into(),
        "ro.adb.secure=1".into(),
        "ro.debuggable=0".into(),
    ])
    .collect()
}

/// What the image's `build.prop` says of its Android. `folder` holds that file.
fn system_image(folder: PathBuf, properties: &str) -> Option<SystemImage> {
    let api = properties.lines().find_map(|line| {
        line.strip_prefix("ro.build.version.sdk=")
            .or_else(|| line.strip_prefix("ro.system.build.version.sdk="))?
            .trim()
            .parse::<u32>()
            .ok()
    })?;
    Some(SystemImage {
        api,
        platform: format!("android-{api}"),
        tag: TAG.into(),
        abi: host_abi()?.into(),
        folder,
        tag_display: None,
    })
}

fn descriptor(name: &str, profile: &Profile, version: &str) -> DeviceDescriptor {
    DeviceDescriptor {
        id: name.to_owned(),
        name: format!("{} (Android {version}, container)", profile.display_name),
        kind: DeviceKind::Emulator,
        platform: DevicePlatform::Android,
        os_version: version.to_owned(),
        model_name: profile.display_name.into(),
        model_identifier: Some(profile.device.into()),
        state: DeviceState::Shutdown,
        backend_id: BACKEND_ID.into(),
        unavailability_reason: None,
        simulator: SimulatorDetails::default(),
    }
}

/// Whether the container runs; one that is gone does not.
async fn running(engine: &Engine, name: &str) -> Result<bool, HostError> {
    let question = [
        "container",
        "inspect",
        "--format",
        "{{.State.Running}}",
        name,
    ];
    match engine.call(&question, ASK).await? {
        Ok(answer) if answer == "true" => Ok(true),
        Ok(answer) if answer == "false" => Ok(false),
        Ok(_) => Err(HostError::Setup(
            "The container engine did not say whether the container runs.".into(),
        )),
        Err(Refused::Missing) => Ok(false),
        Err(Refused::Said(words)) => Err(HostError::Setup(format!(
            "The container engine refused: {words}"
        ))),
    }
}

/// Returns when the container has ended, or when the engine has said nothing of it three times in
/// a row: without its engine nobody reaches the device.
async fn until_ended(engine: &Engine, name: &str) {
    let mut silent = 0;
    loop {
        // A successful wait reports the exit code of this run. A later inspection by
        // name could already see another run. The wait lasts until exit or until
        // dropping this run's tasks cancels it for an intentional stop.
        if let Ok(Ok(code)) = engine.call(&["wait", name], Duration::MAX).await
            && code
                .parse::<u8>()
                .is_ok_and(|exit| exit.to_string() == code)
        {
            return;
        }
        match running(engine, name).await {
            Ok(true) => silent = 0,
            Ok(false) => return,
            Err(_) => silent += 1,
        }
        if silent == 3 {
            return;
        }
        sleep(Duration::from_secs(1)).await;
    }
}

/// Passes each connection to the adb daemon in the container. The daemon asks for the worker's
/// key, so another program of this machine that connects here gets nothing.
async fn relay(listener: TcpListener, engine: Engine, name: String) {
    let mut open = JoinSet::new();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        while open.try_join_next().is_some() {}
        if open.len() < CONNECTIONS {
            let (engine, name) = (engine.clone(), name.clone());
            open.spawn(async move { pass(stream, &engine, &name).await });
        }
    }
}

async fn pass(stream: TcpStream, engine: &Engine, name: &str) {
    let _ = stream.set_nodelay(true);
    let arguments = ["exec", "-i", name, "/system/bin/nc", "127.0.0.1", "5555"];
    let mut command = engine.command(&arguments);
    command.stdin(Stdio::piped()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return;
    };
    let (Some(mut to), Some(mut from)) = (child.stdin.take(), child.stdout.take()) else {
        return;
    };
    let (mut read, mut write) = stream.into_split();
    // Either side ends both. The child is killed as it is dropped.
    tokio::select! {
        _ = tokio::io::copy(&mut read, &mut to) => {}
        _ = tokio::io::copy(&mut from, &mut write) => {}
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn unverified() -> HostError {
    HostError::Setup("Cannot verify that the container belongs to the worker. Inspect the local engine before recovery.".into())
}

/// Ask once for the ID and the worker label, so a name change between two calls cannot
/// supply the ID of one container and the owner of another.
async fn container_id(engine: &Engine, name: &str) -> Result<Option<String>, HostError> {
    let format = format!(r#"{{{{.Id}}}}:{{{{index .Config.Labels "{DEVICE_LABEL}"}}}}"#);
    match engine
        .call(&["container", "inspect", "--format", &format, name], ASK)
        .await?
    {
        Err(Refused::Missing) => Ok(None),
        Ok(reply) => reply
            .strip_suffix(":1")
            .filter(|id| valid_id(id))
            .map(|id| Some(id.to_owned()))
            .ok_or_else(unverified),
        Err(Refused::Said(_)) => Err(unverified()),
    }
}

async fn owned_container(
    engine: &Engine,
    name: &str,
    expected: &Identity,
) -> Result<Option<String>, HostError> {
    let found = container_id(engine, name).await?;
    match (expected, &found) {
        (Identity::Pending, Some(_)) => return Err(unverified()),
        (Identity::Created(id), Some(actual)) if actual != id => return Err(unverified()),
        // A renamed container still exists. Keep its record and other resources.
        (Identity::Created(id), None) if container_id(engine, id).await?.is_some() => {
            return Err(unverified());
        }
        _ => {}
    }
    Ok(found)
}

/// Check the worker label on each part, even on a retry after partial cleanup.
async fn owned_part(engine: &Engine, kind: &str, name: &str) -> Result<bool, HostError> {
    let format = format!(r#"{{{{index .Labels "{DEVICE_LABEL}"}}}}"#);
    match engine
        .call(&[kind, "inspect", "--format", &format, name], ASK)
        .await?
    {
        Err(Refused::Missing) => Ok(false),
        Ok(label) if label == "1" => Ok(true),
        _ => Err(HostError::Setup(format!(
            "Cannot verify that the {kind} belongs to the worker. Inspect the local engine before recovery."
        ))),
    }
}

fn require_record(folder: &Path, expected: &Identity) -> Result<(), HostError> {
    if recorded(folder)?.as_ref() != Some(expected) {
        return Err(unverified());
    }
    Ok(())
}

/// Deletes the container, its network and its volume. What is gone already is no error.
async fn remove(
    engine: &Engine,
    name: &str,
    folder: &Path,
    original: &Identity,
) -> Result<(), HostError> {
    if !is_worker_avd_name(name) {
        return Err(HostError::Setup(format!(
            "{name} is not a device a worker made."
        )));
    }
    require_record(folder, original)?;
    let mut identity = original.clone();
    let engine = engine.local().await?;
    engine.about().await?;
    let mut problem = None;
    // The engine may still be busy with the end of the container.
    for attempt in 0..4 {
        if attempt > 0 {
            sleep(Duration::from_secs(1)).await;
        }
        // Refuse the whole cleanup before deleting anything if even one owner is unknown.
        let container = owned_container(&engine, name, &identity).await?;
        // Pin even a legacy record for the rest of this cleanup, including retries.
        if identity == Identity::Legacy {
            identity = container
                .clone()
                .map_or(Identity::Pending, Identity::Created);
        }
        let network = owned_part(&engine, "network", name).await?;
        let volume = owned_part(&engine, "volume", name).await?;
        problem = None;
        for (target, command) in [
            (container.as_deref(), &["rm", "--force", "--volumes"][..]),
            (network.then_some(name), &["network", "rm"]),
            (volume.then_some(name), &["volume", "rm"]),
        ] {
            let Some(target) = target else { continue };
            // A previous engine request can take seconds. A replacement using
            // the same name must keep its own network, volume and AVD.
            require_record(folder, original)?;
            let mut arguments = command.to_vec();
            arguments.push(target);
            if let Err(Refused::Said(words)) = engine.call(&arguments, WORK).await? {
                problem = Some(words);
                break;
            }
        }
        if problem.is_none() {
            return Ok(());
        }
    }
    Err(HostError::Setup(format!(
        "The container engine did not delete the device: {}",
        problem.unwrap_or_default()
    )))
}

/// Deletes the container a crashed worker left, when the device in `folder` is one. For
/// [`World`], which then deletes the folder; it stays when this fails. Not for an async thread.
pub(crate) fn remove_left(
    folder: &Path,
    name: &str,
    check: impl FnOnce() -> Result<(), HostError>,
) -> Result<(), HostError> {
    // Processes may have taken time to stop. Bind the identity used below to the checked
    // plan, even when this now looks like an emulator with no container record.
    let identity = recorded(folder)?;
    check()?;
    if recorded(folder)? != identity {
        return Err(unverified());
    }
    match identity {
        Some(identity) => remove_with(Engine::find()?, name, folder, identity),
        None => Ok(()),
    }
}

/// Read the identity in a worker AVD folder without opening the engine or changing the world.
/// An emulator has neither record. An incomplete or conflicting pair requires inspection.
pub fn recorded(folder: &Path) -> Result<Option<Identity>, HostError> {
    let meta = match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_dir() => meta,
        _ => return Err(unverified()),
    };
    let marker = read_record(&folder.join(RECORD))?;
    let id = read_record(&folder.join(CONTAINER_ID))?;
    match (marker.as_deref(), id.as_deref()) {
        (None, None) => Ok(None),
        _ if !private(&meta) => Err(unverified()),
        (Some(b"1\n"), None) => Ok(Some(Identity::Legacy)),
        (Some(WITH_ID), Some(PENDING)) => Ok(Some(Identity::Pending)),
        (Some(WITH_ID), Some(bytes)) => {
            let id = std::str::from_utf8(bytes)
                .ok()
                .and_then(|text| text.strip_suffix('\n'))
                .filter(|id| valid_id(id))
                .ok_or_else(unverified)?;
            Ok(Some(Identity::Created(id.to_owned())))
        }
        _ => Err(unverified()),
    }
}

fn private(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid only reads the effective user ID.
    let user = unsafe { libc::geteuid() };
    meta.uid() == user && meta.mode() & 0o077 == 0
}

fn read_record(path: &Path) -> Result<Option<Vec<u8>>, HostError> {
    use std::io::{ErrorKind, Read};

    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || !private(&meta) {
        return Err(unverified());
    }
    let mut bytes = Vec::new();
    file.take(66).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn remove_with(
    engine: Engine,
    name: &str,
    folder: &Path,
    identity: Identity,
) -> Result<(), HostError> {
    let name = name.to_owned();
    let path = folder.to_owned();
    let expected = identity.clone();
    blocking(async move { remove(&engine, &name, &path, &expected).await })??;
    require_record(folder, &identity)
}

#[async_trait]
impl DeviceBackend for ContainerHost {
    async fn devices(&self, _refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(match &*self.inner.stand() {
            Stand::Empty | Stand::Left(..) => Vec::new(),
            Stand::Off(device) => vec![device.row(DeviceState::Shutdown)],
            Stand::Starting(device) => vec![device.row(DeviceState::Booting)],
            Stand::Running(device, running) => {
                vec![device.row(if running.ended.load(Ordering::SeqCst) {
                    DeviceState::Shutdown
                } else {
                    DeviceState::Booted
                })]
            }
            Stand::Stopping(device) => vec![device.row(DeviceState::ShuttingDown)],
        })
    }

    /// A device that runs already stays as it is, as for an emulator.
    async fn boot(&self, id: &str) -> DeviceResult<()> {
        if self.runs(id) {
            return Ok(());
        }
        Ok(self.power_on(id).await?)
    }

    /// Every start here is one without a saved state.
    async fn cold_boot(&self, id: &str) -> DeviceResult<()> {
        Ok(self.power_on(id).await?)
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        Ok(self.power_off(id).await?)
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.session(id)
            .map(|session| session as Arc<dyn DeviceSession>)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_adb::{FakeAdb, Reply};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const PROPERTIES: &str = "ro.build.version.release=15\nro.build.version.sdk=35\n\
         ro.system.product.cpu.abilist=x86_64,arm64-v8a\n";
    const SHELL_IS_NOBODY: &str = "2000 1 0 none 0\n";

    /// An engine that writes down what it is asked and then runs `script`, which sees the
    /// arguments as `$*`.
    fn engine(folder: &Path, script: &str) -> Engine {
        let program = folder.join("docker");
        let calls = folder.join("calls");
        let text = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\n{script}\n",
            calls.display()
        );
        fs::write(&program, text).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        Engine::new(program, Some(folder.to_owned()))
    }

    const LOCAL: &str = r#"case "$1" in
        context) echo unix:///tmp/fake.sock; exit;;
        info) echo '{"OSType":"linux"}'; exit;;
    esac"#;

    const CREATED: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn with_volume(folder: &Path, script: &str) -> Engine {
        let volume = r#"case "$1 $2" in
            'volume create') for name in "$@"; do :; done; echo "$name" > "$HOME/guest"; exit;;
            'volume ls') cat "$HOME/guest"; exit;;
            'volume inspect')
                if [ "$3" != --format ]; then
                    cat <<END
[{"Name":"$3","Driver":"local","Scope":"local","Mountpoint":"$HOME/volumes/$3/_data","Labels":{"dev.tether.fleet.device":"1","dev.tether.fleet.disk-bytes":"536870912"}}]
END
                    exit
                fi;;
            'container inspect')
                if [ "$4" = '{{.State.Running}}' ]; then echo false; exit; fi
                if [ -f "$HOME/refused" ]; then echo refused >&2; exit 1; fi
                if [ ! -f "$HOME/id" ]; then echo 'No such container' >&2; exit 1; fi
                label=1
                if [ -f "$HOME/unowned" ]; then label=0; fi
                case "$4" in
                    *'.Id'*) echo "$(cat "$HOME/id"):$label";;
                    *) echo "$label";;
                esac
                exit;;
        esac
        if [ "$2" = inspect ]; then echo 1; exit; fi"#;
        engine(
            folder,
            &format!(
                "{LOCAL}\n{volume}\n{script}\nif [ \"$1\" = create ]; then echo {CREATED} > \"$HOME/id\"; echo {CREATED}; fi"
            ),
        )
    }

    fn calls(folder: &Path) -> Vec<String> {
        fs::read_to_string(folder.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Copies `build.prop` and what init does out of the made-up image.
    fn copies() -> String {
        format!(
            "for to in \"$@\"; do :; done; case \"$*\" in \
             'cp '*':/system/build.prop '*) printf '{}' > \"$to\";; \
             'cp '*':/system/etc/init/hw '*) mkdir \"$to\"; echo 'on boot' > \"$to/init.rc\"; \
             echo 'service zygote /bin/app' > \"$to/init.zygote64.rc\";; esac",
            PROPERTIES.replace('\n', "\\n")
        )
    }

    #[test]
    fn init_leaves_the_machine_alone_before_it_does_anything_of_its_own() {
        let folder = tempfile::tempdir().unwrap();
        let (image, own) = (folder.path().join("init"), folder.path().join("hw"));
        fs::create_dir(&image).unwrap();
        let service = "service zygote /bin/app\n    class main\n";
        fs::write(image.join("init.zygote64.rc"), service).unwrap();
        assert!(changed_init(&image, &own).is_err(), "no init.rc");
        let main = "on early-init\n    start ueventd\n    mount pstore pstore /sys/fs/pstore\n";
        fs::write(image.join("init.rc"), main).unwrap();
        fs::write(image.join("init.usb.rc"), "on boot\n").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", image.join("init.zygote32.rc")).unwrap();

        changed_init(&image, &own).unwrap();
        let read = |name: &str| fs::read_to_string(own.join(name)).unwrap();
        assert_eq!(fs::read_dir(&own).unwrap().count(), 2);
        let services = read("init.zygote64.rc");
        let rights = services.lines().nth(1).unwrap();
        assert!(rights.starts_with("    capabilities CHOWN ") && rights.contains(" SYS_ADMIN "));
        for never in ["SYS_TIME", "SYS_MODULE", "SYS_RAWIO"] {
            assert!(!rights.contains(never), "{rights}");
        }
        assert!(services.ends_with("\n    class main\n"));
        let init = read("init.rc");
        assert!(init.starts_with("on early-init\n    chown root root /system/etc/init/hw\n"));
        assert!(init.ends_with("\n\non early-init\n    start ueventd\n"));
        for step in [
            "chown root root /system/etc/init/hw/init.zygote64.rc",
            "chown root root /data/misc/adb/adb_keys",
            "mount none none /proc/sys/kernel remount bind ro\n    \
             mount none /proc/sys/kernel /proc/sys/kernel bind",
            "mount none /dev/.mmap_rnd_bits /proc/sys/vm/mmap_rnd_bits bind",
            "mount tmpfs tmpfs /dev/input ro mode=755,size=4k",
        ] {
            assert!(init.contains(&format!("    {step}\n")), "{step}: {init}");
        }
    }

    #[test]
    fn of_the_block_devices_android_writes_to_its_own_alone() {
        let steps = first_steps(&[], &["zram0".into()]);
        let at = |step: &str| {
            let found = steps.find(&format!("    {step}\n"));
            found.unwrap_or_else(|| panic!("{step}: {steps}"))
        };
        let kept = at("mount none /sys/devices/virtual/block /dev/.blocks bind");
        let closed = at("mount none none /sys/devices remount bind ro");
        let back = at("mount none /dev/.blocks /sys/devices/virtual/block bind");
        let zram = at("mount none none /sys/devices/virtual/block/zram0 remount bind ro");
        assert!(kept < closed && closed < back && back < zram, "{steps}");
        assert!(!blocks().iter().any(|name| name.starts_with("loop")));
    }

    #[tokio::test]
    async fn an_image_whose_init_is_not_known_makes_no_device() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let script = "case \"$*\" in *:/system/etc/init/hw*) \
                      echo 'Error response from daemon: Could not find the file /system/etc/init/hw \
                      in container x' >&2; exit 1;; esac";
        let host = host(at, with_volume(at, script), Adb::new(at.join("none")));
        let error = host.prepare(&small()).await.unwrap_err().to_string();
        assert!(error.contains("does not know"), "{error}");
        assert!(host.is_empty() && host.inner.world.worker_avds().is_empty());
    }

    fn host(folder: &Path, engine: Engine, client: Adb) -> ContainerHost {
        let (world, recovery) = World::open(&folder.join("world")).unwrap();
        fs::write(world.user_home().join("adbkey.pub"), "public key").unwrap();
        let options = ContainerOptions {
            root: folder.join("world"),
            image: "registry.example.com/android@sha256:0".into(),
            agent_dex: None,
            test_names: true,
            start: StartOptions::default(),
        };
        let room: RoomCheck = Box::new(|_| Ok(()));
        let capacity = Capacity {
            room,
            available: |_| Some(5 << 30),
            root: folder.to_owned(),
            bytes: storage::DEFAULT_BYTES,
        };
        ContainerHost::assemble(world, engine, client, None, options, recovery, capacity)
    }

    fn small() -> LeaseRequest {
        LeaseRequest {
            memory_mb: 512,
            ..LeaseRequest::default()
        }
    }

    #[test]
    fn a_container_publishes_nothing_and_nobody_in_it_becomes_root() {
        let phone = Profile::named("phone").unwrap();
        let request = LeaseRequest::default();
        let made = arguments("Fleet-CI-1", "image@sha256:0", &phone, &request);
        let text = made.join(" ");
        for part in [
            "--pull never",
            "--network Fleet-CI-1",
            "--memory 2048m --memory-swap 2048m",
            "--mount type=bind,src=/dev/null,dst=/system/xbin/su --tmpfs /sys/kernel:ro,size=4k,mode=755 image@sha256:0 ",
            "ro.adb.secure=1 ro.debuggable=0",
            "androidboot.redroid_width=1080 androidboot.redroid_height=2340",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        for never in ["--publish", "-p", "--network host", "--device"] {
            assert!(!made.iter().any(|one| one == never) && !text.contains(&format!(" {never} ")));
        }
        let offline = LeaseRequest {
            block_network: true,
            ..request
        };
        let made = arguments("Fleet-CI-1", "image@sha256:0", &phone, &offline);
        assert!(made.join(" ").contains("--network none"));
    }

    #[test]
    fn a_request_names_a_container_by_its_prefix() {
        let image = "container/registry.example.com/android@sha256:0";
        assert_eq!(
            image_of(Some(image)),
            Some("registry.example.com/android@sha256:0")
        );
        assert_eq!(image_of(Some("android-35")), None);
        assert_eq!(image_of(None), None);
    }

    #[tokio::test]
    async fn a_device_is_written_down_before_the_engine_makes_it_and_goes_whole() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        // The first thing the engine is asked for finds the record on disk.
        let script = format!(
            "case \"$*\" in 'network create'*) ls '{0}'/world/avd/*/container > '{0}/seen';; esac; {1}",
            at.display(),
            copies()
        );
        let host = host(at, with_volume(at, &script), Adb::new(at.join("none")));
        let made = host.prepare(&small()).await.unwrap();
        let id = made.descriptor.id;
        assert!(fs::read_to_string(at.join("seen")).unwrap().contains(&id));
        assert_eq!(
            fs::read_to_string(host.inner.folder(&id).join(CONTAINER_ID)).unwrap(),
            format!("{CREATED}\n")
        );
        assert_eq!((made.image.api, made.image.version().as_str()), (35, "15"));
        assert_eq!(made.image.app_abis(), ["x86_64", "arm64-v8a"]);
        assert_eq!(made.descriptor.name, "Pixel 5 (Android 15, container)");
        assert!(host.is_off(&id) && !host.runs(&id) && !host.is_empty());
        assert!(host.prepare(&small()).await.is_err(), "one device");

        host.shut_down().await.unwrap();
        assert!(host.is_empty());
        assert!(host.inner.world.worker_avds().is_empty());
        let calls = calls(at);
        let copies: Vec<_> = calls
            .iter()
            .filter(|line| line.starts_with("cp "))
            .collect();
        assert_eq!(copies.len(), 4);
        assert!(
            copies
                .iter()
                .all(|line| line.contains(&format!("{CREATED}:/")))
        );
        assert_eq!(
            calls[calls.len() - 3..],
            [
                format!("rm --force --volumes {CREATED}"),
                format!("network rm {id}"),
                format!("volume rm {id}"),
            ]
        );
        assert!(host.prepare(&small()).await.is_err(), "it is shut down");
    }

    #[tokio::test]
    async fn a_device_that_cannot_be_made_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let script = "case $1 in create) echo 'Error response from daemon: no' >&2; exit 1;; \
                      rm) echo 'Error response from daemon: No such container: x' >&2; exit 1;; esac";
        let host = host(at, with_volume(at, script), Adb::new(at.join("none")));
        let error = host.prepare(&small()).await.unwrap_err().to_string();
        assert!(error.contains("refused: no"), "{error}");
        assert!(host.is_empty() && host.inner.world.worker_avds().is_empty());
        assert!(calls(at).iter().any(|call| call.starts_with("network rm ")));
    }

    #[tokio::test]
    async fn a_device_the_engine_keeps_is_not_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let script = format!(
            "case $1 in rm) echo 'Error response from daemon: busy' >&2; exit 1;; esac; {}",
            copies()
        );
        let host = host(at, with_volume(at, &script), Adb::new(at.join("none")));
        let id = host.prepare(&small()).await.unwrap().descriptor.id;
        let error = host.shut_down().await.unwrap_err().to_string();
        assert!(error.contains("did not delete"), "{error}");
        assert!(!host.is_empty());
        assert_eq!(host.inner.world.worker_avds(), [id]);
    }

    #[tokio::test]
    async fn a_full_engine_rejects_new_work_and_rechecks_before_start() {
        fn available(root: &Path) -> Option<u64> {
            fs::read_to_string(root.join("free")).ok()?.parse().ok()
        }
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let mut host = host(at, with_volume(at, &copies()), Adb::new(at.join("none")));
        Arc::get_mut(&mut host.inner).unwrap().capacity.available = available;
        let free = at.join("free");
        let required = crate::capacity::DISK_FLOOR + storage::DEFAULT_BYTES;
        fs::write(&free, (required - 1).to_string()).unwrap();
        let error = host.prepare(&small()).await.unwrap_err().to_string();
        assert!(error.contains("disk space"), "{error}");
        assert!(host.is_empty());
        let refused = calls(at);
        assert!(
            refused
                .iter()
                .any(|line| line.contains("dev.tether.fleet.disk-bytes=536870912"))
        );
        assert!(refused.iter().any(|line| line.starts_with("volume rm ")));
        assert!(!refused.iter().any(|line| line.starts_with("create ")));

        fs::write(&free, required.to_string()).unwrap();
        let id = host.prepare(&small()).await.unwrap().descriptor.id;
        fs::remove_file(&free).unwrap();
        let error = host.power_on(&id).await.unwrap_err().to_string();
        assert!(error.contains("measure disk space"), "{error}");
        assert!(host.is_off(&id));
        assert!(!calls(at).iter().any(|line| line.starts_with("start ")));
        host.shut_down().await.unwrap();
        assert!(host.is_empty());
    }

    fn changes(folder: &Path) -> Vec<String> {
        calls(folder)
            .into_iter()
            .filter(|call| {
                matches!(
                    call.split_whitespace().next(),
                    Some("start" | "kill" | "rm")
                ) || call.starts_with("volume rm ")
                    || call.starts_with("network rm ")
            })
            .collect()
    }

    #[tokio::test]
    async fn a_prepared_container_must_still_belong_to_this_worker() {
        for (file, value) in [
            ("unowned", ""),
            ("id", OTHER),
            ("id", "short"),
            ("refused", ""),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let at = folder.path();
            let script = format!("if [ \"$1\" = start ]; then exit 1; fi\n{}", copies());
            let host = host(at, with_volume(at, &script), Adb::new(at.join("none")));
            let name = host.prepare(&small()).await.unwrap().descriptor.id;
            // The original volume and its capacity claim have not changed.
            fs::write(at.join(file), value).unwrap();
            assert!(host.power_on(&name).await.is_err());
            assert!(changes(at).is_empty(), "{:?}", changes(at));
            assert!(host.shut_down().await.is_err());
            assert!(changes(at).is_empty());
            assert_eq!(host.inner.world.worker_avds(), [name]);
        }
    }

    #[tokio::test]
    async fn a_failed_start_never_kills_a_replacement_and_can_retry_cleanup() {
        for replaced in [true, false] {
            let folder = tempfile::tempdir().unwrap();
            let at = folder.path();
            let after = if replaced { OTHER } else { CREATED };
            let script = format!(
                "if [ \"$1\" = start ]; then echo {after} > \"$HOME/id\"; exit 1; fi\n{}",
                copies()
            );
            let host = host(at, with_volume(at, &script), Adb::new(at.join("none")));
            let name = host.prepare(&small()).await.unwrap().descriptor.id;
            assert!(host.power_on(&name).await.is_err());
            let mut expected = vec![format!("start {CREATED}")];
            if replaced {
                assert!(host.shut_down().await.is_err());
                assert!(!host.is_empty());
                fs::write(at.join("id"), CREATED).unwrap();
            } else {
                expected.push(format!("kill {CREATED}"));
                assert!(host.is_off(&name));
            }
            assert_eq!(changes(at), expected);
            host.shut_down().await.unwrap();
            expected.extend([
                format!("rm --force --volumes {CREATED}"),
                format!("network rm {name}"),
                format!("volume rm {name}"),
            ]);
            assert_eq!(changes(at), expected);
            assert!(host.is_empty());
        }
    }

    #[tokio::test]
    async fn a_receipt_changed_by_a_slow_removal_protects_the_replacement() {
        for (stage, allowed) in [("rm --force", 1), ("network rm", 2), ("volume rm", 3)] {
            let folder = tempfile::tempdir().unwrap();
            let at = folder.path();
            let script = format!(
                r#"if [ "$1 $2" = "{stage}" ]; then
                    for receipt in "$HOME"/world/avd/*/container-id; do
                        echo {OTHER} > "$receipt" || exit 1
                    done
                fi
                {}"#,
                copies()
            );
            let host = host(at, with_volume(at, &script), Adb::new(at.join("none")));
            let name = host.prepare(&small()).await.unwrap().descriptor.id;
            let device = host.inner.folder(&name);
            let commands = [
                format!("rm --force --volumes {CREATED}"),
                format!("network rm {name}"),
                format!("volume rm {name}"),
            ];
            assert!(host.shut_down().await.is_err(), "{stage}");
            assert_eq!(changes(at), commands[..allowed], "{stage}");
            assert_eq!(
                recorded(&device).unwrap(),
                Some(Identity::Created(OTHER.into()))
            );
            assert!(!host.is_empty());
            assert!(host.shut_down().await.is_err());
            assert_eq!(
                changes(at),
                commands[..allowed],
                "no retry against a replacement"
            );
        }
    }

    #[tokio::test]
    async fn damaged_container_identity_blocks_start_and_release() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let script = format!("if [ \"$1\" = start ]; then exit 1; fi\n{}", copies());
        let host = host(at, with_volume(at, &script), Adb::new(at.join("none")));
        let name = host.prepare(&small()).await.unwrap().descriptor.id;
        let id = host.inner.folder(&name).join("container-id");
        fs::write(&id, "broken\n").unwrap();
        assert!(host.power_on(&name).await.is_err());
        assert!(host.shut_down().await.is_err());
        assert!(changes(at).is_empty());
        assert!(id.is_file());
    }

    #[tokio::test]
    async fn losing_the_private_identity_during_creation_publishes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let script =
            r#"if [ "$1" = create ]; then chmod 0644 "$HOME"/world/avd/*/container-id; fi"#;
        let host = host(at, with_volume(at, script), Adb::new(at.join("none")));
        assert!(host.prepare(&small()).await.is_err());
        assert!(host.shut_down().await.is_err());
        assert!(changes(at).is_empty());
        assert!(!calls(at).iter().any(|call| call.starts_with("cp ")));
        assert_eq!(host.inner.world.worker_avds().len(), 1);
    }

    #[test]
    fn recovery_needs_the_complete_private_container_id_or_a_legacy_record() {
        let root = tempfile::tempdir().unwrap();
        let at = root.path();
        let name = avd::new_name(true);
        let folder = at.join(format!("{name}.avd"));
        record(&folder).unwrap();
        let marker = folder.join(CONTAINER_ID);
        let pending = recorded(&folder).unwrap().unwrap();
        assert_eq!(pending, Identity::Pending);
        let script = format!("{LOCAL}\ncase $1 in container) echo {CREATED}:1;; *) echo 1;; esac");
        assert!(remove_with(engine(at, &script), &name, &folder, pending).is_err());
        assert!(changes(at).is_empty());
        for text in ["", "partial", CREATED, &format!("{CREATED}\nmore")] {
            fs::write(&marker, text).unwrap();
            assert!(recorded(&folder).is_err());
        }
        fs::write(&marker, format!("{CREATED}\n")).unwrap();
        let other = at.join("other");
        fs::hard_link(&marker, &other).unwrap();
        assert!(recorded(&folder).is_err());
        fs::remove_file(&marker).unwrap();
        std::os::unix::fs::symlink(&other, &marker).unwrap();
        assert!(recorded(&folder).is_err());
        fs::remove_file(&marker).unwrap();
        assert!(
            recorded(&folder).is_err(),
            "losing a new receipt cannot turn it into an older record"
        );
        fs::write(folder.join(RECORD), b"1\n").unwrap();
        let legacy = recorded(&folder).unwrap().unwrap();
        assert_eq!(legacy, Identity::Legacy);
        remove_with(engine(at, &script), &name, &folder, legacy).unwrap();
        assert_eq!(changes(at)[0], format!("rm --force --volumes {CREATED}"));
        fs::rename(other, marker).unwrap();
        assert!(
            recorded(&folder).is_err(),
            "unexpected ID with a legacy marker"
        );
        fs::remove_file(folder.join(RECORD)).unwrap();
        assert!(recorded(&folder).is_err(), "orphaned container ID");
    }

    #[test]
    fn a_renamed_container_is_not_gone_and_its_storage_stays() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let name = avd::new_name(true);
        let identity = Identity::Created(CREATED.into());
        let device = at.join(format!("{name}.avd"));
        record(&device).unwrap();
        fs::write(device.join(CONTAINER_ID), format!("{CREATED}\n")).unwrap();
        let script = format!(
            r#"{LOCAL}
            if [ "$1" = container ]; then
                if [ "$5" = "{CREATED}" ]; then echo "{CREATED}:1"; exit; fi
                echo 'No such container' >&2; exit 1
            fi
            echo 1"#
        );
        assert!(remove_with(engine(at, &script), &name, &device, identity.clone()).is_err());
        assert!(changes(at).is_empty());
        let gone = format!(
            "{LOCAL}\nif [ \"$1\" = container ]; then echo 'No such container' >&2; exit 1; fi\necho 1"
        );
        remove_with(engine(at, &gone), &name, &device, identity).unwrap();
        assert_eq!(
            changes(at),
            [format!("network rm {name}"), format!("volume rm {name}")]
        );
    }

    #[tokio::test]
    async fn racing_workers_count_both_claims_without_touching_a_running_guest() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let names = [avd::new_name(true), avd::new_name(true)];
        let volumes = names.iter().map(|name| serde_json::json!({
            "Name":name, "Driver":"local", "Scope":"local",
            "Mountpoint":at.join("volumes").join(name).join("_data"),
            "Labels":{ "dev.tether.fleet.device":"1", "dev.tether.fleet.disk-bytes":"536870912" }
        })).collect::<Vec<_>>();
        let script = format!(
            "case \"$2\" in ls) echo '{}';; inspect) echo '{}';; *) exit 1;; esac",
            names.join("\n"),
            serde_json::to_string(&volumes).unwrap()
        );
        let engine = engine(at, &script);
        let check = |name| {
            storage::check(&engine, at, storage::DEFAULT_BYTES, Some(name), |_| {
                Some((5 << 30) - 1)
            })
        };
        let (left, right) = tokio::join!(check(&names[0]), check(&names[1]));
        for answer in [left, right] {
            assert!(answer.unwrap_err().to_string().contains("disk space"));
        }
        assert!(
            calls(at)
                .iter()
                .all(|line| line.starts_with("volume ls ") || line.starts_with("volume inspect "))
        );
    }

    fn legacy_device(at: &Path, name: &str) -> PathBuf {
        let device = at.join(format!("{name}.avd"));
        record(&device).unwrap();
        fs::remove_file(device.join(CONTAINER_ID)).unwrap();
        fs::write(device.join(RECORD), b"1\n").unwrap();
        device
    }

    #[test]
    fn recovery_keeps_unknown_resources_and_refuses_remote_engines() {
        let name = avd::new_name(true);
        for script in [
            "echo ssh://elsewhere.invalid".to_owned(),
            format!(
                "{LOCAL}\ncase $1 in container) echo {CREATED}:1;; volume) echo 0;; *) echo 1;; esac"
            ),
            format!(
                "{LOCAL}\ncase $1 in container) echo {CREATED}:1;; network) exit 1;; *) echo 1;; esac"
            ),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let at = folder.path();
            let device = legacy_device(at, &name);
            let error = remove_with(engine(at, &script), &name, &device, Identity::Legacy)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("verify") || error.contains("this machine"),
                "{error}"
            );
            assert!(
                !calls(at)
                    .iter()
                    .any(|line| line.split_whitespace().any(|arg| arg == "rm"))
            );
        }
    }

    #[test]
    fn an_unknown_or_linked_record_never_reaches_an_engine() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let name = avd::new_name(true);
        let device = at.join(format!("{name}.avd"));
        record(&device).unwrap();
        let marker = device.join(RECORD);
        fs::write(&marker, b"0\n").unwrap();
        assert!(remove_left(&device, &name, || Ok(())).is_err());
        let other = at.join("other");
        fs::rename(&marker, &other).unwrap();
        fs::write(&other, b"1\n").unwrap();
        std::os::unix::fs::symlink(&other, &marker).unwrap();
        assert!(remove_left(&device, &name, || Ok(())).is_err());
        assert!(other.is_file() && device.is_dir());
    }

    #[test]
    fn what_a_crashed_worker_left_goes_only_when_the_engine_says_so() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let name = avd::new_name(true);
        let gone = "echo \"Error response from daemon: No such container: x\" >&2; exit 1";
        let device = legacy_device(at, &name);
        remove_with(
            engine(at, &format!("{LOCAL}\n{gone}")),
            &name,
            &device,
            Identity::Legacy,
        )
        .unwrap();
        let away = "echo 'Cannot connect to the Docker daemon at unix:///x' >&2; exit 1";
        assert!(remove_with(engine(at, away), &name, &device, Identity::Legacy).is_err());
        assert!(remove_with(engine(at, ""), "--all", &device, Identity::Legacy).is_err());
        // The folder of an emulator is none of the engine's business.
        remove_left(at, &name, || Ok(())).unwrap();
    }

    #[tokio::test]
    async fn a_device_whose_shell_could_become_root_is_not_offered() {
        for (who, closing, offered) in [
            (SHELL_IS_NOBODY, "exit 0", true),
            ("2000 1 0 0 0\n", "exit 0", false),
            ("2000 1 1 none 0\n", "exit 0", false),
            ("2000 0 0 none 0\n", "exit 0", false),
            ("0 1 0 none 0\n", "exit 0", false),
            ("2000 1 0 none 1\n", "exit 0", false),
            (SHELL_IS_NOBODY, "exit 1", false),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let at = folder.path();
            let fake = FakeAdb::start(move |_| Reply::ok(who)).await;
            let host = host(at, engine(at, closing), fake.adb());
            let closed = host.inner.close("Fleet-CI-1", "127.0.0.1:1").await;
            assert_eq!(closed.is_ok(), offered, "{who} {closing}");
        }
    }

    #[tokio::test]
    async fn a_container_exit_is_final_even_if_the_name_is_running_again() {
        for code in [0, 137] {
            let folder = tempfile::tempdir().unwrap();
            let at = folder.path();
            let script = format!(
                r#"
                case "$1" in
                    wait) echo "engine notice" >&2; echo {code};;
                    container)
                        if [ -f "$HOME/seen" ]; then echo false
                        else touch "$HOME/seen"; echo true; fi;;
                    *) exit 1;;
                esac"#
            );
            tokio::time::timeout(
                Duration::from_secs(10),
                until_ended(&engine(at, &script), "guest"),
            )
            .await
            .unwrap();
            assert_eq!(calls(at), ["wait guest"]);
        }
    }

    #[tokio::test]
    async fn partial_engine_answers_do_not_prove_that_a_container_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let script = r#"
            n=$(wc -l < "$HOME/calls")
            case $((n + 0)) in
                1) printf 'notice\n137\n';;
                2) echo fal;;
                3) echo 137; exit 1;;
                4) echo true;;
                5) exit 1;;
                *) echo false;;
            esac"#;
        tokio::time::timeout(
            Duration::from_secs(10),
            until_ended(&engine(at, script), "guest"),
        )
        .await
        .unwrap();
        let inspect = "container inspect --format {{.State.Running}} guest";
        assert_eq!(
            calls(at),
            [
                "wait guest",
                inspect,
                "wait guest",
                inspect,
                "wait guest",
                inspect
            ]
        );

        // Shutdown also checks this answer before considering the container stopped.
        assert!(running(&engine(at, "echo unknown"), "guest").await.is_err());
        let gone = "echo 'Error response from daemon: No such container: guest' >&2; exit 1";
        assert!(!running(&engine(at, gone), "guest").await.unwrap());
    }

    #[tokio::test]
    async fn an_intentional_stop_drops_the_monitor_before_the_engine_stops_the_guest() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        let engine = engine(at, "exec sleep 30");
        let (ended, outcome) = tokio::sync::oneshot::channel();
        let tasks = Tasks(vec![tokio::spawn(async move {
            until_ended(&engine, "guest").await;
            let _ = ended.send(());
        })]);
        tokio::time::timeout(Duration::from_secs(10), async {
            while calls(at).is_empty() {
                tokio::task::yield_now().await;
            }
            drop(tasks);
            assert!(outcome.await.is_err(), "reported a crash during shutdown");
        })
        .await
        .unwrap();
        assert_eq!(calls(at), ["wait guest"]);
    }

    #[tokio::test]
    async fn adb_reaches_the_container_through_the_engine() {
        let folder = tempfile::tempdir().unwrap();
        let engine = engine(folder.path(), "exec cat");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let _tasks = Tasks(vec![tokio::spawn(relay(
            listener,
            engine,
            "Fleet-CI-1".into(),
        ))]);
        for _ in 0..CONNECTIONS + 2 {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream.write_all(b"CNXN").await.unwrap();
            let mut answer = [0; 4];
            tokio::time::timeout(Duration::from_secs(20), stream.read_exact(&mut answer))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&answer, b"CNXN");
            stream.shutdown().await.unwrap();
            let _ = stream.read(&mut answer).await;
        }
        assert_eq!(
            calls(folder.path())[0],
            "exec -i Fleet-CI-1 /system/bin/nc 127.0.0.1 5555"
        );
    }

    #[tokio::test]
    async fn an_image_for_this_machine_is_asked_for_and_never_fetched() {
        let info = "context) echo unix:///run/docker.sock;; info) echo '{\"OSType\":\"linux\"}'";
        let own = if host_abi() == Some("x86_64") {
            ("amd64", "arm64")
        } else {
            ("arm64", "amd64")
        };
        for (answer, said) in [
            (format!("echo {}", own.0), None),
            (format!("echo {}", own.1), Some("another one")),
            (
                "echo 'Error: No such image: x' >&2; exit 1".into(),
                Some("docker pull android@sha256:0"),
            ),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let script = format!("case $1 in {info};; image) {answer};; esac");
            let engine = engine(folder.path(), &script);
            let checked = check_image(&engine.local().await.unwrap(), "android@sha256:0").await;
            match said {
                None => assert!(checked.is_ok(), "{checked:?}"),
                Some(said) => {
                    let error = checked.unwrap_err().to_string();
                    assert!(error.contains(said), "{error}");
                }
            }
            assert!(
                !calls(folder.path())
                    .iter()
                    .any(|call| call.contains("pull"))
            );
        }
    }
}
