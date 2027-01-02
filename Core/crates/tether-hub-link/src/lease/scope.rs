//! The Mac's side of each hold: where its files live, how its channel reaches it, and the
//! cleanup that runs before the device is released.
//!
//! A [`Registry`] lives as long as the link to the hub. It keeps the lease folders of this
//! process under one session folder, locked while the process runs, so that a Mac that starts
//! again removes what a crashed run left behind without touching another running Tether's
//! folders. Each agent circuit's agent is wrapped ([`Registry::wrap`]) so that its release first
//! ends the channel, waits for its streams, deletes the lease's folder and only then releases the
//! device. A device whose operation did not end within [`CLEANUP_LIMIT`], or whose folder could
//! not be deleted, is quarantined at once: the Mac reports it unavailable and refuses new holds on
//! it. The registry keeps waiting for the operation, deletes the files once it ended (trying a few
//! times, with growing pauses) and lifts the quarantine.
//!
//! An operation that was cut off may still be finished by the Mac's own tools. The device then
//! stays out until the operation's time limit passed or the device was shut down, and only until
//! a shutdown when the operation already met its limit. A restart shuts the device down itself, so
//! after one that was cut off a shutdown counts only once the device ran again.
//!
//! All of this concerns every Mac that lets agents hold devices, whatever else it offers them:
//! without any [`Feature`] a hold still has its marker, its builds and its cleanup, and only
//! takes no channel.
//!
//! A build the hub sends is handed to the device beside the channel, and is an operation of the
//! hold like the channel's own: one at a time with them, marked, waited for and quarantined the
//! same way.
//!
//! The hold's screen ([`super::screen`]) has a socket of its own beside the channel, and takes
//! turns with the hold's tool calls ([`super::turn`]). The hold waits for it, and so for the last
//! finger to be lifted, as it waits for an operation.
//!
//! The services of a hold's adb ([`super::adb`]) end with the hold and need neither: its device is
//! deleted, and with it whatever they left.
//!
//! Port rules ([`super::ports`]) end with the hold too, before the device is released, and a
//! device that does not confirm it is quarantined while Tether tries again. They need no marker
//! on the disk: each belongs to a socket of this process, and ends with it in a crash.
//!
//! A lab phone takes no channel, no files and no port rules, but its installs are operations like
//! any other. Nothing here shuts a phone down, so one that met its time limit is over only once the
//! phone's operator made sure of it ([`markers::may_still_run`]).
//!
//! A restart does not free a device. Each hold has markers on the disk ([`markers`]), so the next
//! run keeps out the device of every folder it cannot delete, and of every operation that may
//! still go on.
//!
//! The quarantine belongs to the lease folder and not to one registry: a program that replaces its
//! link to the hub opens a second registry while the first still cleans up, and a device the first
//! keeps out stays out on the second.
//!
//! Several Tether processes may share one lease folder (one per device, say). Each takes the
//! folder's own lock file while it removes what ended runs left and starts its session folder, so
//! no process removes a session folder another one is still setting up.
//!
//! A hold has at most one channel at a time. Once a channel has ended and every stream on it
//! has finished, including a device operation it started, the hold takes a new one, so a client
//! whose connection dropped can open another and find its files where it left them. Nothing a
//! channel asked for is ever run again on the next.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tokio_util::task::task_tracker::TaskTrackerToken;

use super::activity::Activity;
use super::adb::Services;
use super::markers::{self, HoldMarkers, Leftover, LeftoverKind, Until, Wait};
use super::port_list::PortList;
use super::ports::Ports;
use super::screen::{INPUT_GOES_ON, Options, Screen};
use super::server::{self, LeaseDevice};
use super::store::{self, FreeSpace, Reserved, Store};
use super::turn::{Guard, Turn};
use super::{
    CLEANUP_LIMIT, DeviceOperation, Feature, MAX_STREAMS, OLD_HUB, QUARANTINED, QUARANTINED_PORTS,
    QUARANTINED_RESTART, QUARANTINED_RESTART_TIMED_OUT, QUARANTINED_RUNNING, QUARANTINED_TIMED_OUT,
    QUARANTINED_UNSURE, STALL, TOOL,
};
use crate::agent::{
    ClaimError, DeviceAgent, Rebuilt, Reply, Request, SAVE_BASELINE, SAVE_COMMANDS, SAVE_REFUSED,
    build, restart,
};
use crate::lab::{LAB_CLEANING, LAB_READY, LAB_UNFINISHED, valid_alias};
use crate::protocol::DeviceSummary;

/// Where a Mac that lets agents hold devices keeps track of the holds, and what its owner
/// turned on beside them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseConfig {
    /// The folder that holds the markers of every hold and its files: Tether's own, never one a
    /// person uses.
    pub folder: PathBuf,
    /// What a hold may do through a channel; empty offers none.
    pub features: Vec<Feature>,
    /// The ports of a held device that port rules may use; None for any.
    pub ports: Option<PortList>,
    /// The free disk space, in bytes, that files kept for a hold and copies to its device leave.
    pub keep_free: u64,
}

/// The most holds a registry tracks at once. Each takes an agent circuit, which the connector
/// already bounds lower.
const MAX_SLOTS: usize = 256;
/// The lock file in a session folder.
const LOCK: &str = ".lock";
/// The lock file in the lease folder, held while a process cleans up and starts its session.
const ROOT_LOCK: &str = ".registry.lock";
/// How long a channel request waits for the hold to take a channel: the last one may still be
/// ending, or an operation it started may still run. The hub waits a little longer.
pub const SLOT_WAIT: Duration = Duration::from_secs(8);
/// What a claim hears when the Mac cannot write the hold's marker.
const NO_MARKER: &str =
    "Tether could not prepare this hold on the Mac. Check the Mac's free space and try again.";
/// What a build hears when the Mac cannot write the marker for it.
pub(crate) const NO_BUILD_MARKER: &str =
    "Tether could not prepare this on the Mac. Check the Mac's free space and try again.";
/// The pauses between tries to delete a quarantined hold's files.
const REMOVE_RETRIES: [Duration; 5] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(4),
    Duration::from_secs(15),
    Duration::from_secs(60),
];

/// A byte stream the channel is served on.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// A channel circuit the connector dialed for a hold.
pub struct Delivery {
    pub socket: Box<dyn Io>,
    /// What the hub allows on it, already narrowed to what the Mac offers.
    pub allow: Vec<Feature>,
    /// The ports the Mac's pool allows port rules to use; None for any.
    pub pool_ports: Option<PortList>,
    /// Counts the channel against the connector's circuits while it lives.
    pub permit: Option<OwnedSemaphorePermit>,
}

pub struct Registry {
    session: PathBuf,
    _lock: std::fs::File,
    features: Vec<Feature>,
    ports: Option<PortList>,
    keep_free: u64,
    free: FreeSpace,
    stall: Duration,
    /// [`CLEANUP_LIMIT`], except in a test that shortens it.
    pub(super) cleanup_limit: Duration,
    slots: Mutex<HashMap<String, Slot>>,
    /// Woken when a hold takes a channel again or ends.
    slot_ready: Notify,
    /// The one waiting channel request of each hold, by agent circuit.
    waiting: Mutex<HashMap<String, Arc<Waiting>>>,
    /// What the transfers of every hold will take on the volume.
    reserved: Reserved,
    /// Counts the agents that have not released their device yet.
    agents: TaskTracker,
    quarantine: Arc<Quarantine>,
    /// Ended runs' folders this start could not delete.
    leftovers_kept: usize,
}

/// Where the connector hands a hold its channel.
struct Slot {
    /// None while the hold has a channel.
    deliver: Option<oneshot::Sender<Delivery>>,
    activity: Activity,
    /// None on a device or a Mac that offers no screen.
    screen: Option<Arc<Screen>>,
}

/// The devices of one lease folder kept from new holds, for every registry of this process.
#[derive(Default)]
struct Quarantine {
    /// Why each device is kept, by the digest of its id and the marker that says so on the disk.
    /// A device can have more than one reason, and comes back when the last one is gone.
    devices: Mutex<HashMap<String, BTreeMap<PathBuf, Cause>>>,
    /// Who to tell when that changes: one per link to the hub that still lives.
    changed: Mutex<Vec<Weak<Notify>>>,
}

/// One reason to keep a device.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// An operation still runs in this process, which says when it ends.
    Running,
    /// A hold's files are not deleted yet.
    Files,
    /// The device did not confirm that a hold's port rules are gone.
    Ports,
    /// An operation may still go on, and nothing will say when it ends.
    Unsure {
        wait: Wait,
        /// The device was seen running since.
        ran: bool,
    },
}

impl Cause {
    fn reason(self) -> &'static str {
        match self {
            Self::Running => QUARANTINED_RUNNING,
            Self::Files => QUARANTINED,
            Self::Ports => QUARANTINED_PORTS,
            Self::Unsure { wait, .. } => match (wait.until, wait.restarts) {
                (Until::Time(_), false) => QUARANTINED_UNSURE,
                (Until::Time(_), true) => QUARANTINED_RESTART,
                (Until::Shutdown, false) => QUARANTINED_TIMED_OUT,
                (Until::Shutdown, true) => QUARANTINED_RESTART_TIMED_OUT,
            },
        }
    }

    fn unsure(wait: Wait) -> Self {
        Self::Unsure { wait, ran: false }
    }

    fn passed(self) -> bool {
        matches!(self, Self::Unsure { wait, .. } if wait.until.passed())
    }

    /// Take in that the device is in `state` now, and say whether that ends the wait. A
    /// shutdown does, but a restart that was cut off may be on its way through its own. It gets
    /// its time, and one that met its limit is over with a shutdown of the device after it ran
    /// again: nothing starts the next step of a restart that was cut off.
    fn ended_by(&mut self, state: &str) -> bool {
        let Self::Unsure { wait, ran } = self else {
            return false;
        };
        *ran |= matches!(state, "booting" | "booted");
        state == "shutdown" && (!wait.restarts || (*ran && wait.until == Until::Shutdown))
    }
}

/// A hold's waiting channel request, which a newer one replaces.
struct Waiting {
    replaced: CancellationToken,
    permit: Mutex<Option<OwnedSemaphorePermit>>,
}

/// A place in the queue for a hold's slot: at most one per hold.
pub struct ChannelRequest {
    registry: Arc<Registry>,
    circuit: String,
    waiting: Arc<Waiting>,
}

impl ChannelRequest {
    /// Resolves when a newer request took this one's place, and its permit.
    pub async fn replaced(&self) {
        self.waiting.replaced.cancelled().await;
    }

    /// The permit, for the channel's delivery; None once a newer request has it.
    pub fn take_permit(&self) -> Option<OwnedSemaphorePermit> {
        lock(&self.waiting.permit).take()
    }
}

impl Drop for ChannelRequest {
    fn drop(&mut self) {
        let mut waiting = lock(&self.registry.waiting);
        if waiting
            .get(&self.circuit)
            .is_some_and(|current| Arc::ptr_eq(current, &self.waiting))
        {
            waiting.remove(&self.circuit);
        }
    }
}

impl Quarantine {
    /// The quarantine of `folder`. It is kept while the process runs, as a device whose files
    /// cannot be deleted stays out until Tether restarts.
    fn of(folder: &Path) -> io::Result<Arc<Self>> {
        static FOLDERS: LazyLock<Mutex<HashMap<PathBuf, Arc<Quarantine>>>> =
            LazyLock::new(Mutex::default);
        let folder = folder.canonicalize()?;
        Ok(lock(&FOLDERS).entry(folder).or_default().clone())
    }

    fn keep(&self, device: &str, marker: &Path, cause: Cause) {
        lock(&self.devices)
            .entry(device.to_owned())
            .or_default()
            .insert(marker.to_owned(), cause);
        self.changed();
    }

    fn lift(&self, device: &str, marker: &Path) {
        let mut devices = lock(&self.devices);
        let Some(causes) = devices.get_mut(device) else {
            return;
        };
        let lifted = causes.remove(marker).is_some();
        if causes.is_empty() {
            devices.remove(device);
        }
        drop(devices);
        if lifted {
            self.changed();
        }
    }

    fn reason(&self, device: &str) -> Option<&'static str> {
        lock(&self.devices)
            .get(device)?
            .values()
            .find(|cause| !cause.passed())
            .map(|cause| cause.reason())
    }

    /// Lift what is over: a wait whose time passed or that the device's `state` ends, and
    /// files another Tether process deleted meanwhile.
    fn settle(&self, device: &str, state: &str) {
        let over: Vec<_> = lock(&self.devices)
            .get_mut(device)
            .into_iter()
            .flatten()
            .filter_map(|(marker, cause)| {
                let over = match cause {
                    Cause::Running => false,
                    Cause::Files => !marker.exists(),
                    Cause::Ports => state == "shutdown",
                    Cause::Unsure { .. } => {
                        cause.ended_by(state) || cause.passed() || !marker.exists()
                    }
                };
                over.then(|| marker.clone())
            })
            .collect();
        for marker in over {
            // The marker of files is gone already; one that stays says the same at the next start.
            let _ = store::remove_any(&marker);
            self.lift(device, &marker);
        }
    }

    fn changed(&self) {
        lock(&self.changed).retain(|changed| match changed.upgrade() {
            Some(changed) => {
                changed.notify_one();
                true
            }
            None => false,
        });
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Registry {
    /// Take `config.folder`, remove what earlier runs left in it, and start a session folder.
    pub fn open(config: &LeaseConfig) -> io::Result<Arc<Self>> {
        Self::open_with(config, Arc::new(store::volume_free_space), STALL)
    }

    /// As [`Self::open`], with the free space and stall limit given, for tests.
    pub fn open_with(
        config: &LeaseConfig,
        free: FreeSpace,
        stall: Duration,
    ) -> io::Result<Arc<Self>> {
        std::fs::create_dir_all(&config.folder)?;
        store::create_private(&config.folder)?;
        let quarantine = Quarantine::of(&config.folder)?;
        // Another process cleaning up here waits until this one holds its session's lock.
        let root_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(config.folder.join(ROOT_LOCK))?;
        rustix::fs::flock(&root_lock, rustix::fs::FlockOperation::LockExclusive)?;
        let leftovers_kept = remove_leftovers(&config.folder, &quarantine);
        if leftovers_kept > 0 {
            eprintln!(
                "Tether keeps {leftovers_kept} lease folder(s) of an earlier run, whose files cannot be deleted or whose operation may still run. It tries again at the next start."
            );
        }
        let session = config.folder.join(random_name());
        store::create_private(&session)?;
        let lock_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(session.join(LOCK))?;
        rustix::fs::flock(
            &lock_file,
            rustix::fs::FlockOperation::NonBlockingLockExclusive,
        )?;
        drop(root_lock);
        let mut features = config.features.clone();
        features.sort();
        features.dedup();
        Ok(Arc::new(Self {
            session,
            _lock: lock_file,
            features,
            ports: config.ports.clone(),
            keep_free: config.keep_free,
            free,
            stall,
            cleanup_limit: CLEANUP_LIMIT,
            slots: Mutex::default(),
            slot_ready: Notify::new(),
            waiting: Mutex::default(),
            reserved: Reserved::default(),
            agents: TaskTracker::new(),
            quarantine,
            leftovers_kept,
        }))
    }

    /// How many folders of ended runs this start left in place, because something in them could
    /// not be deleted or says that an operation may still go on.
    pub fn leftovers_kept(&self) -> usize {
        self.leftovers_kept
    }

    /// What this Mac offers.
    pub fn features(&self) -> &[Feature] {
        &self.features
    }

    /// Where this run keeps its lease folders.
    pub fn session_folder(&self) -> &Path {
        &self.session
    }

    /// Who to tell when a device is quarantined or comes back, for as long as it lives.
    pub fn notify_on_change(&self, changed: &Arc<Notify>) {
        lock(&self.quarantine.changed).push(Arc::downgrade(changed));
    }

    pub fn is_quarantined(&self, device: &str) -> bool {
        self.quarantined_for(device).is_some()
    }

    /// Why `device` takes no new hold, when it does not.
    fn quarantined_for(&self, device: &str) -> Option<&'static str> {
        let reason = self.quarantine.reason(&markers::digest(device))?;
        Some(if valid_alias(device) {
            LAB_UNFINISHED
        } else {
            reason
        })
    }

    /// Report a quarantined device as unavailable, unless what it says of itself, or the time,
    /// ended the quarantine.
    pub fn mark(&self, device: &mut DeviceSummary) {
        self.quarantine
            .settle(&markers::digest(&device.id), &device.state);
        if let Some(reason) = self.quarantined_for(&device.id) {
            if let Some(lab) = &mut device.lab {
                // The lab closes the phone for the same operation and says so itself, unless it
                // has not looked since.
                if device.state == "unavailable" {
                    return;
                }
                if lab.state == LAB_READY {
                    lab.state = LAB_CLEANING.into();
                }
            }
            device.state = "unavailable".into();
            device.unavailable_reason = Some(reason.into());
            device.session = None;
        }
    }

    /// Keep `device` quarantined for what `cleanup` left and for an operation that may still go
    /// on, finish the cleanup, and lift the quarantine when nothing is left.
    fn finish_later(
        self: &Arc<Self>,
        device: &str,
        markers: Option<Arc<HoldMarkers>>,
        cleanup: Cleanup,
    ) {
        let Some(markers) = markers else {
            return;
        };
        let device = markers::digest(device);
        let (operations, store) = match cleanup {
            Cleanup::Done => return self.keep_if_unsure(&device, &markers),
            Cleanup::Running { operations, store } => {
                self.quarantine
                    .keep(&device, markers.running_marker(), Cause::Running);
                (Some(operations), store)
            }
            Cleanup::Undeletable(store) => {
                self.quarantine
                    .keep(&device, markers.hold_marker(), Cause::Files);
                self.keep_if_unsure(&device, &markers);
                (None, Some(store))
            }
        };
        let registry = self.clone();
        tokio::spawn(async move {
            let running = operations.is_some();
            if let Some(operations) = operations {
                all_ended(&operations).await;
            }
            for (attempt, pause) in REMOVE_RETRIES.into_iter().enumerate() {
                tokio::time::sleep(pause).await;
                let deleted = match &store {
                    Some(store) => store.remove_all().await.is_ok(),
                    None => true,
                };
                if deleted {
                    markers.files_deleted();
                } else if attempt == 0 {
                    registry
                        .quarantine
                        .keep(&device, markers.hold_marker(), Cause::Files);
                }
                // The files' own reason is in place before the operation's goes.
                if attempt == 0 && running {
                    registry.keep_if_unsure(&device, &markers);
                }
                if deleted {
                    registry.quarantine.lift(&device, markers.hold_marker());
                    return;
                }
            }
        });
    }

    /// Keep `device` quarantined while `ports` may still have rules on it, and try again to end
    /// them. A device that stays silent comes back when it was shut down.
    fn close_later(self: &Arc<Self>, device: &str, marker: PathBuf, ports: Arc<Ports>) {
        let device = markers::digest(device);
        self.quarantine.keep(&device, &marker, Cause::Ports);
        let registry = self.clone();
        tokio::spawn(async move {
            for pause in REMOVE_RETRIES {
                tokio::time::sleep(pause).await;
                if ports.close().await {
                    registry.quarantine.lift(&device, &marker);
                    return;
                }
            }
        });
    }

    /// Keep the device while an operation of the hold may still go on, or stop keeping it for
    /// one: none of them runs in this process any more.
    fn keep_if_unsure(&self, device: &str, markers: &HoldMarkers) {
        match markers.left() {
            Some(wait) => {
                self.quarantine
                    .keep(device, markers.running_marker(), Cause::unsure(wait));
            }
            None => self.quarantine.lift(device, markers.running_marker()),
        }
    }

    /// Wait up to `limit` until every agent released its device and deleted its hold's files. A
    /// Tether that ends sooner leaves markers, which keep the devices out at the next start.
    pub async fn wait_for_releases(&self, limit: Duration) {
        self.agents.close();
        let _ = tokio::time::timeout(limit, self.agents.wait()).await;
    }

    /// Wrap the agent of agent circuit `circuit` on `device`, or refuse it when the device is
    /// quarantined.
    pub fn wrap(
        self: &Arc<Self>,
        circuit: String,
        device: String,
        agent: Arc<dyn DeviceAgent>,
    ) -> Option<Arc<dyn DeviceAgent>> {
        if self.is_quarantined(&device) {
            return None;
        }
        Some(Arc::new(ScopedAgent {
            inner: agent,
            registry: self.clone(),
            circuit,
            device,
            state: Mutex::new(ScopeState::default()),
            _counted: self.agents.token(),
        }))
    }

    /// Queue a channel request for the hold on agent circuit `circuit`. A hold has one channel,
    /// so it has one request waiting: a newer one ends the older one and takes over its permit,
    /// and `permit` is asked for one only when there is none. None for a hold that is not
    /// claimed here, or without a permit.
    pub fn request_channel(
        self: &Arc<Self>,
        circuit: &str,
        permit: impl FnOnce() -> Option<OwnedSemaphorePermit>,
    ) -> Option<ChannelRequest> {
        if !lock(&self.slots).contains_key(circuit) {
            return None;
        }
        let mut all = lock(&self.waiting);
        let older = all.get(circuit).and_then(|older| {
            older.replaced.cancel();
            lock(&older.permit).take()
        });
        let waiting = Arc::new(Waiting {
            replaced: CancellationToken::new(),
            permit: Mutex::new(Some(older.or_else(permit)?)),
        });
        all.insert(circuit.to_owned(), waiting.clone());
        Some(ChannelRequest {
            registry: self.clone(),
            circuit: circuit.to_owned(),
            waiting,
        })
    }

    /// The way to hand a channel to the hold on agent circuit `circuit`. While a channel is open,
    /// or its streams still finish, the hold takes no other and this gives none; it gives none
    /// for a hold that is not claimed here either.
    pub fn take_slot(&self, circuit: &str) -> Option<oneshot::Sender<Delivery>> {
        lock(&self.slots).get_mut(circuit)?.deliver.take()
    }

    /// The activity of the hold on agent circuit `circuit`, for the circuit of its channel to
    /// report ([`crate::WsByteStream::reporting`]).
    pub fn activity(&self, circuit: &str) -> Option<Activity> {
        Some(lock(&self.slots).get(circuit)?.activity.clone())
    }

    /// The screen of the hold on agent circuit `circuit`. None for a hold that is not claimed here
    /// or has none.
    pub(crate) fn screen(&self, circuit: &str) -> Option<Arc<Screen>> {
        lock(&self.slots).get(circuit)?.screen.clone()
    }

    /// Serve `socket` as the screen of the hold on `circuit`, which waits for it before it
    /// releases the device. A socket that comes after the hold's end is dropped. `kept` lives as
    /// long as the socket is served.
    pub(crate) fn serve_screen(
        &self,
        circuit: &str,
        socket: Box<dyn Io>,
        options: Options,
        kept: impl Send + 'static,
    ) {
        // Under the lock: a hold that ends takes its slot away first and then waits.
        if let Some(screen) = lock(&self.slots)
            .get(circuit)
            .and_then(|slot| slot.screen.as_ref())
        {
            screen.spawn(socket, options, kept);
        }
    }

    /// As [`Self::take_slot`], but waits up to [`SLOT_WAIT`] for a hold whose last channel, or
    /// an operation it started, is still ending. Gives none at once for a hold that is not
    /// claimed here, and as soon as the hold ends.
    pub async fn wait_slot(&self, circuit: &str) -> Option<oneshot::Sender<Delivery>> {
        let deadline = tokio::time::Instant::now() + SLOT_WAIT;
        loop {
            let ready = self.slot_ready.notified();
            tokio::pin!(ready);
            ready.as_mut().enable();
            if let Some(slot) = lock(&self.slots).get_mut(circuit)?.deliver.take() {
                return Some(slot);
            }
            tokio::time::timeout_at(deadline, ready).await.ok()?;
        }
    }

    /// Wait for the hold's slot ([`Self::wait_slot`]) and then for `dial`, both within `limit`.
    /// A dial that fails or never ends gives the slot back, so the hold takes the next channel.
    pub async fn slot_and_dial<T, E>(
        &self,
        circuit: &str,
        limit: Duration,
        dial: impl Future<Output = Result<T, E>>,
    ) -> Option<(oneshot::Sender<Delivery>, T)> {
        tokio::time::timeout(limit, async {
            let slot = self.wait_slot(circuit).await?;
            Some((slot, dial.await.ok()?))
        })
        .await
        .ok()?
    }

    /// Narrow what the hub allows to what this Mac offers.
    pub fn narrow(&self, allow: &[Feature]) -> Vec<Feature> {
        let mut allow: Vec<_> = allow
            .iter()
            .copied()
            .filter(|feature| self.features.contains(feature))
            .collect();
        allow.sort();
        allow.dedup();
        allow
    }
}

/// Remove every session folder whose run has ended: one whose lock nobody holds. Runs under the
/// lease folder's own lock, which it leaves alone. The device of a hold whose files cannot be
/// removed, or whose operation may still go on, is quarantined, and the folder stays for the next
/// start; returns how many of those there are.
fn remove_leftovers(folder: &Path, quarantine: &Quarantine) -> usize {
    let Ok(children) = std::fs::read_dir(folder) else {
        return 1;
    };
    let mut kept = 0;
    for child in children {
        let Ok(child) = child else {
            kept += 1;
            continue;
        };
        if child.file_name() == ROOT_LOCK {
            continue;
        }
        let path = child.path();
        let Ok(kind) = child.file_type() else {
            kept += 1;
            continue;
        };
        let live = kind.is_dir()
            && match std::fs::File::open(path.join(LOCK)) {
                Ok(file) => {
                    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                        .is_err()
                }
                Err(_) => false,
            };
        if live {
            continue;
        }
        if (kind.is_dir() && keep_leftovers(&path, quarantine)) || store::remove_any(&path).is_err()
        {
            kept += 1;
        }
    }
    kept
}

/// Delete the files of every hold that the ended run of `session` marked, and quarantine the
/// devices that cannot be handed on yet. Says whether there are any, whose markers must stay.
fn keep_leftovers(session: &Path, quarantine: &Quarantine) -> bool {
    let Ok(children) = std::fs::read_dir(session) else {
        return false;
    };
    let mut keep = false;
    for leftover in children
        .flatten()
        .filter_map(|child| Leftover::read(child.path()))
    {
        let cause = match leftover.kind {
            LeftoverKind::Files(files) if store::remove_any(&files).is_err() => Some(Cause::Files),
            LeftoverKind::Operation(wait) if !wait.until.passed() => Some(Cause::unsure(wait)),
            _ => None,
        };
        match cause {
            Some(cause) => {
                quarantine.keep(&leftover.device, &leftover.marker, cause);
                keep = true;
            }
            None => {
                let _ = store::remove_any(&leftover.marker);
                quarantine.lift(&leftover.device, &leftover.marker);
            }
        }
    }
    keep
}

/// What is left of a hold's cleanup when the device is released.
enum Cleanup {
    Done,
    /// An operation on the device did not end in time; the files wait for it.
    Running {
        operations: [TaskTracker; 3],
        store: Option<Arc<Store>>,
    },
    /// The files could not be deleted.
    Undeletable(Arc<Store>),
}

/// Wait until the operations of every closed tracker ended.
async fn all_ended(operations: &[TaskTracker]) {
    for tracker in operations {
        tracker.wait().await;
    }
}

pub(super) fn random_name() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random source works");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Default)]
struct ScopeState {
    cancel: CancellationToken,
    activity: Activity,
    /// The hold's port rules, on a device whose ports Tether reaches.
    ports: Option<Arc<Ports>>,
    /// The hold's adb services, on a device that has them.
    adb: Option<Arc<Services>>,
    /// The hold's operations on the device ([`server::Channel::operations`]).
    operations: TaskTracker,
    /// The builds of the hub the device works with. Apart from `operations`, which a channel that
    /// ended waits for before the hold takes the next one.
    builds: TaskTracker,
    /// The hold's screen socket, until its fingers are lifted.
    screens: TaskTracker,
    /// Whose turn it is on the device: the hold's tool calls or its screen's input.
    turn: Turn,
    /// The hold's installs ([`server::Channel::installs`]).
    installs: Arc<std::sync::atomic::AtomicU64>,
    /// The hold's one operation on the device ([`server::Channel::on_device`]).
    on_device: Arc<tokio::sync::Mutex<()>>,
    /// Kept from the moment the held device is being saved until the hold is over.
    saved: Option<(tokio::sync::OwnedMutexGuard<()>, Guard)>,
    task: Option<JoinHandle<()>>,
    store: Option<Arc<Store>>,
    /// The hold's markers on the disk, from its start.
    markers: Option<Arc<HoldMarkers>>,
    released: bool,
}

struct ScopedAgent {
    inner: Arc<dyn DeviceAgent>,
    registry: Arc<Registry>,
    circuit: String,
    device: String,
    state: Mutex<ScopeState>,
    /// Counts this agent until it is dropped ([`Registry::wait_for_releases`]).
    _counted: TaskTrackerToken,
}

impl ScopedAgent {
    /// The hold began: mark it on the disk, make its store and wait for its channel.
    fn start(&self) -> io::Result<()> {
        let mut state = lock(&self.state);
        if state.released || state.markers.is_some() {
            return Ok(());
        }
        let folder = self.registry.session.join(random_name());
        // A hold that gets no channel still has its builds marked.
        state.markers = Some(HoldMarkers::begin(&folder, &self.device)?);
        if valid_alias(&self.device) {
            // Nothing of a hold may stay on a lab phone, so it takes no channel.
            return Ok(());
        }
        let store = Store::sharing(
            folder.clone(),
            self.registry.free.clone(),
            self.registry.reserved.clone(),
            self.registry.keep_free,
        );
        let (deliver, mut delivery) = oneshot::channel();
        let device = self.inner.lease_device();
        let screen = device
            .as_ref()
            .filter(|_| self.registry.features.contains(&Feature::Screen))
            .and_then(|device| device.screen())
            .map(|device| {
                Arc::new(Screen {
                    device,
                    agent: self.inner.clone(),
                    turn: state.turn.clone(),
                    activity: state.activity.clone(),
                    cancel: state.cancel.clone(),
                    tasks: state.screens.clone(),
                    one: Arc::new(Semaphore::new(1)),
                })
            });
        {
            let mut slots = lock(&self.registry.slots);
            if slots.len() >= MAX_SLOTS {
                return Ok(());
            }
            let slot = Slot {
                deliver: Some(deliver),
                activity: state.activity.clone(),
                screen,
            };
            slots.insert(self.circuit.clone(), slot);
        }
        let cancel = state.cancel.clone();
        let activity = state.activity.clone();
        let operations = state.operations.clone();
        let installs = state.installs.clone();
        let on_device = state.on_device.clone();
        let ports = device
            .as_ref()
            .filter(|_| self.registry.features.contains(&Feature::Ports))
            .and_then(|device| device.ports())
            .map(|device| Ports::new(device, activity.clone(), self.registry.ports.clone()));
        state.ports = ports.clone();
        let adb = device
            .as_ref()
            .filter(|_| self.registry.features.contains(&Feature::Adb))
            .and_then(|device| device.adb())
            .map(|device| Services::new(device, activity.clone()));
        state.adb = adb.clone();
        let registry = self.registry.clone();
        let circuit = self.circuit.clone();
        let channel_store = store.clone();
        let markers = state.markers.clone();
        state.store = Some(store);
        state.task = Some(tokio::spawn(async move {
            let Some(markers) = markers else {
                return;
            };
            loop {
                let received = tokio::select! {
                    () = cancel.cancelled() => return,
                    received = &mut delivery => received,
                };
                // A sender dropped without a channel (the connector could not dial) leaves the
                // hold free for the next one.
                if let Ok(delivery) = received {
                    let channel = server::Channel {
                        store: channel_store.clone(),
                        device: device.clone(),
                        allow: delivery.allow,
                        pool_ports: delivery.pool_ports,
                        cancel: cancel.clone(),
                        stall: registry.stall,
                        operations: operations.clone(),
                        working: super::WORKING_INTERVAL,
                        installs: installs.clone(),
                        on_device: on_device.clone(),
                        markers: markers.clone(),
                        ports: ports.clone(),
                        adb: adb.clone(),
                        activity: activity.clone(),
                        transfers: Arc::new(Semaphore::new(MAX_STREAMS)),
                    };
                    serve_one(delivery.socket, channel).await;
                    drop(delivery.permit);
                }
                if cancel.is_cancelled() {
                    return;
                }
                let (deliver, next) = oneshot::channel();
                match lock(&registry.slots).get_mut(&circuit) {
                    Some(slot) => slot.deliver = Some(deliver),
                    None => return,
                }
                registry.slot_ready.notify_waiters();
                delivery = next;
            }
        }));
        Ok(())
    }

    /// The turn for a tool call, or what it hears while the hold's screen has it.
    fn turn(&self) -> Result<Guard, Reply> {
        let turn = lock(&self.state).turn.call();
        turn.ok_or_else(|| Reply::Failed {
            message: INPUT_GOES_ON.into(),
        })
    }

    /// Have the device work with `build` as an operation of the channel would ([`server::run`]):
    /// in a task of its own that the hold waits for when the request is cut off, one at a time
    /// with the channel's operations, and marked on the disk from its start to the end the agent
    /// reports. `restarts` says that the work restarts the device. The error is what the request
    /// hears when the work did not start or was lost.
    async fn run_build<T: Send + 'static>(
        &self,
        build: &build::Staged,
        restarts: bool,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, Rebuilt> {
        // Every step ends within it, and nothing starts the next step after a crash.
        const LIMIT: Duration = DeviceOperation::LONGEST_LIMIT;
        let failed = |message: &str, changed| Rebuilt {
            reply: Reply::Failed {
                message: message.into(),
            },
            changed,
        };
        let (one, builds, markers) = {
            let state = lock(&self.state);
            (
                state.on_device.clone().try_lock_owned(),
                state.builds.clone(),
                state.markers.clone(),
            )
        };
        let Ok(one) = one else {
            return Err(failed(server::DEVICE_BUSY, false));
        };
        let Some(markers) = markers else {
            return Err(failed(NO_BUILD_MARKER, false));
        };
        if restarts {
            markers.restarts();
        }
        if markers.running(LIMIT, true).is_err() {
            return Err(failed(NO_BUILD_MARKER, false));
        }
        let build = build.clone();
        builds
            .spawn(async move {
                let done = markers.while_running(LIMIT, work).await;
                markers.ended(build.end(), LIMIT);
                drop(one);
                done
            })
            .await
            .map_err(|_| failed("The Mac lost track of this. Check the device state.", true))
    }

    /// End the channel, wait for its streams and for any operation on the device, end the port
    /// rules, delete the lease's files. Says what is left when an operation did not end within
    /// [`CLEANUP_LIMIT`] (it could still change the device for the next holder) or the files could
    /// not be deleted, and beside it the port rules that may not be gone.
    async fn clean_up(&self) -> (Cleanup, Option<Arc<Ports>>) {
        lock(&self.registry.slots).remove(&self.circuit);
        self.registry.slot_ready.notify_waiters();
        let (task, store, ports, adb, operations) = {
            let mut state = lock(&self.state);
            state.released = true;
            state.cancel.cancel();
            (
                state.task.take(),
                state.store.take(),
                state.ports.take(),
                state.adb.clone(),
                [
                    state.operations.clone(),
                    state.builds.clone(),
                    state.screens.clone(),
                ],
            )
        };
        let deadline = tokio::time::Instant::now() + self.registry.cleanup_limit;
        if let Some(mut task) = task
            && tokio::time::timeout_at(deadline, &mut task).await.is_err()
        {
            task.abort();
            let _ = task.await;
        }
        // The task above no longer runs, so nothing reopens the first tracker or adds a rule.
        for tracker in &operations {
            tracker.close();
        }
        let close_ports = async {
            let ports = ports?;
            let closed = tokio::time::timeout_at(deadline, ports.close()).await;
            (closed != Ok(true)).then_some(ports)
        };
        let finish = async {
            if tokio::time::timeout_at(deadline, all_ended(&operations))
                .await
                .is_err()
            {
                return Cleanup::Running { operations, store };
            }
            let Some(store) = store else {
                return Cleanup::Done;
            };
            if store.remove_all().await.is_ok() {
                return Cleanup::Done;
            }
            // A blocking copy that the cancel could not stop may still be finishing.
            tokio::time::sleep(Duration::from_millis(500)).await;
            match store.remove_all().await {
                Ok(()) => Cleanup::Done,
                Err(_) => Cleanup::Undeletable(store),
            }
        };
        // What a shell left running goes with its device, which nobody else gets.
        let close_adb = async {
            if let Some(adb) = adb {
                let _ = tokio::time::timeout_at(deadline, adb.close()).await;
            }
        };
        let (cleanup, ports, ()) = tokio::join!(finish, close_ports, close_adb);
        (cleanup, ports)
    }
}

/// Serve one channel until it ends and every stream on it has finished. When the hold ends
/// meanwhile, streams get [`CLEANUP_LIMIT`] to finish their answer.
async fn serve_one(socket: Box<dyn Io>, channel: server::Channel) {
    let (cancel, operations) = (channel.cancel.clone(), channel.operations.clone());
    let mut tasks = JoinSet::new();
    server::serve(socket, Arc::new(channel), &mut tasks).await;
    // The channel ends once its streams and its operations on the device ended: an operation
    // whose client went away still runs to its end before another channel is taken.
    let finished = async {
        while tasks.join_next().await.is_some() {}
        operations.close();
        operations.wait().await;
        operations.reopen();
    };
    tokio::select! {
        () = finished => return,
        () = cancel.cancelled() => {}
    }
    let _ = tokio::time::timeout(CLEANUP_LIMIT, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
}

#[async_trait::async_trait]
impl DeviceAgent for ScopedAgent {
    async fn claim(&self) -> Result<(), ClaimError> {
        self.inner.claim().await?;
        // The last hold may have ended between the request for this circuit and the claim, and
        // left the device quarantined. The caller releases a refused claim.
        if let Some(reason) = self.registry.quarantined_for(&self.device) {
            return Err(reason.into());
        }
        self.start().map_err(|_| ClaimError::from(NO_MARKER))
    }

    async fn renew(&self) -> bool {
        self.inner.renew().await
    }

    fn stopped(&self) -> bool {
        self.inner.stopped()
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        self.inner.frame().await
    }

    fn frame_sent(&self) {
        self.inner.frame_sent();
    }

    fn allows_watching(&self) -> bool {
        self.inner.allows_watching()
    }

    fn start_seconds(&self) -> u64 {
        self.inner.start_seconds()
    }

    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply {
        // A hub that answers the request itself never forwards it; one that does is too old.
        if request.tool == TOOL {
            return Reply::Failed {
                message: OLD_HUB.into(),
            };
        }
        if request.tool == SAVE_BASELINE {
            // Nothing else may change the device from here on: no command, adb, copy or install runs
            // now and no finger is down, and after a save that began none of them starts until
            // the hold is over.
            let (one, turn) = {
                let state = lock(&self.state);
                (state.on_device.clone().try_lock_owned(), state.turn.call())
            };
            let kept = match (one, turn) {
                (Ok(one), Some(turn)) => (one, turn),
                (one, _) => {
                    let busy = one.map_or(server::DEVICE_BUSY, |_| INPUT_GOES_ON);
                    return Reply::Failed {
                        message: format!(
                            "{SAVE_REFUSED}{busy} Nothing was saved, and the hold goes on."
                        ),
                    };
                }
            };
            let adb = lock(&self.state).adb.clone();
            if adb.as_ref().is_some_and(|adb| !adb.hold_still()) {
                return Reply::Failed {
                    message: SAVE_COMMANDS.into(),
                };
            }
            let reply = self.inner.call(request, cancel).await;
            if matches!(reply, Reply::Done { .. }) {
                lock(&self.state).saved = Some(kept);
            } else if let Some(adb) = adb {
                adb.go_on();
            }
            return reply;
        }
        let turn = match self.turn() {
            Ok(turn) => turn,
            Err(refused) => return refused,
        };
        let Some(build) = self.inner.kept_build(&request) else {
            return self.inner.call(request, cancel).await;
        };
        let inner = self.inner.clone();
        self.run_build(&build, false, async move {
            // With the work, which goes on when the request is cut off.
            let _turn = turn;
            inner.call(request, cancel).await
        })
        .await
        .unwrap_or_else(|failed| failed.reply)
    }

    fn kept_build(&self, request: &Request) -> Option<build::Staged> {
        self.inner.kept_build(request)
    }

    async fn install(&self, build: &build::Staged, cancel: CancellationToken) -> Reply {
        let turn = match self.turn() {
            Ok(turn) => turn,
            Err(refused) => return refused,
        };
        let (inner, staged) = (self.inner.clone(), build.clone());
        self.run_build(build, false, async move {
            let _turn = turn;
            inner.install(&staged, cancel).await
        })
        .await
        .unwrap_or_else(|failed| failed.reply)
    }

    async fn restart_with_build(
        &self,
        build: &build::Staged,
        app: &str,
        settings: &Map<String, Value>,
        cancel: CancellationToken,
    ) -> Rebuilt {
        let turn = match self.turn() {
            Ok(turn) => turn,
            Err(reply) => {
                return Rebuilt {
                    reply,
                    changed: false,
                };
            }
        };
        let (inner, staged, app) = (self.inner.clone(), build.clone(), app.to_owned());
        let settings = settings.clone();
        self.run_build(build, true, async move {
            let _turn = turn;
            inner
                .restart_with_build(&staged, &app, &settings, cancel)
                .await
        })
        .await
        .unwrap_or_else(|mut failed| {
            if let (false, Reply::Failed { message }) = (failed.changed, &mut failed.reply) {
                message.push_str(restart::NOTHING_RESTARTED);
            }
            failed
        })
    }

    async fn installed(&self, app: &str, cancel: CancellationToken) -> bool {
        self.inner.installed(app, cancel).await
    }

    async fn release(&self) {
        let (cleanup, ports) = self.clean_up().await;
        let markers = lock(&self.state).markers.take();
        if let (Some(ports), Some(markers)) = (ports, &markers) {
            self.registry
                .close_later(&self.device, markers.ports_marker(), ports);
        }
        if let (Cleanup::Done, Some(markers)) = (&cleanup, &markers) {
            markers.files_deleted();
        }
        self.registry.finish_later(&self.device, markers, cleanup);
        self.inner.release().await;
    }

    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        self.inner.lease_device()
    }

    fn lease_activity(&self) -> Option<Activity> {
        Some(lock(&self.state).activity.clone())
    }

    fn lease_installs(&self) -> u64 {
        let state = lock(&self.state);
        if let Some(adb) = &state.adb {
            adb.count_installs(&state.installs);
        }
        state.installs.load(std::sync::atomic::Ordering::SeqCst)
    }
}
