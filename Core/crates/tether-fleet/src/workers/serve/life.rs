//! The life of the worker's one device: a place in the pool, the device, the link to the hub, one
//! lease or none, and the end. Whatever goes wrong after the place is taken goes through the same
//! end, which gives the place back only once the device is confirmed gone.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tether_android_host::avd::GpuMode;
use tether_android_host::container::USUAL_MEMORY_MB;
use tether_android_host::host::{Fill, HostState, Made};
use tether_android_host::{AndroidHost, ContainerHost, Isolation, LeaseRequest};
use tether_core::device::{DeviceBackend, DeviceRegistry};
use tether_core::host::NoObserver;
use tether_core::model::DeviceState;
use tether_core::review::ReviewStore;
use tether_core::tools::{HostPaths, ToolHost};
use tether_device_agent::{AdbHost, DeviceScreens};
use tether_fleet_client::worker::{Held, Platform};
use tether_hub_link::UpdateOptions;
use tether_hub_link::baseline::report::{Reporter, android_sdk};
use tether_hub_link::connector::{Connector, ConnectorConfig};
use tether_hub_link::device_filter::SCREEN_H264;
use tether_hub_link::load::{LOAD_FRESH_FOR, LoadWatch, SystemLoad};
use tether_hub_link::protocol::{DeviceSummary, LOAD_INTERVAL, WorkerBackend, WorkerPreparation};
use tether_hub_link::service_headers::HeaderFile;
use tether_hub_link::sessions::DEFAULT_GRACE;
use tether_hub_link::spool::Spool;
use tether_hub_link::system::HostSystem;

use super::actions::{Host, Measured, Parts as HostParts, row};
use super::adb::WorkerAdb;
use super::approvals::Approvals;
use super::events::Output;
use super::hold::{Guest, Holds, NoLocalAgents, Parts, Rules};
use super::options::Options;
use super::screens::Screens;
use super::signals::Stops;
use super::slot::{Permit, PoolSlot, draining};
use super::x86sim::Simulator;
use crate::workers::plan::Readings;
use crate::workers::store;

/// The free disk space without which no device is made, whatever else the workers file asks.
const LEAST_DISK_GB: f64 = 4.0;
/// How often an unused device's worker looks whether it should give the device up.
const LOOK: Duration = Duration::from_secs(3);
/// After this a start is reported as slow.
const SLOW_START: Duration = Duration::from_secs(120);
/// The same for creating the device and for deleting it.
const SLOW_CREATION: Duration = Duration::from_secs(60);
const SLOW_CLEANUP: Duration = Duration::from_secs(120);
/// The agent whose lease ended still gets the answer to its last request.
const LAST_WORDS: Duration = Duration::from_secs(2);
/// How long the end waits for the hub to take the last events.
const FLUSH: Duration = Duration::from_secs(3);
/// Files of the agent's tools, gone with the device.
const FILES: &str = "AgentFiles";
/// Which agents held the device; it outlives a crash, so the hub's build record can be right.
const LEASES: &str = "Leases";

/// The emulator host, as far as a worker needs it. Tests put a made-up one here.
#[async_trait]
pub trait Machine: Guest + 'static {
    /// Whether this machine can make the device; changes nothing.
    fn check(&self, request: &LeaseRequest) -> Result<(), String>;
    async fn make(&self, request: &LeaseRequest, fill: Option<Fill>) -> Result<Made, String>;
    async fn start(&self, id: &str) -> Result<Measured, String>;
    /// Deletes the device, waiting for a start under way, and takes no other. An error means it
    /// may still be there.
    async fn retire(&self) -> Result<(), String>;
    /// Nothing of a device is left.
    fn is_empty(&self) -> bool;
    fn backend(self: Arc<Self>) -> Arc<dyn DeviceBackend>;
    /// The way to the adb daemon of its device.
    fn adb(self: Arc<Self>) -> Arc<dyn AdbHost>;
    /// The Android versions there are images for.
    fn versions(&self) -> Vec<String>;
    /// The live pictures of its device and the way for touches, and whether H.264 is among them.
    fn screens(self: Arc<Self>) -> Option<(Arc<dyn DeviceScreens>, bool)> {
        None
    }
}

#[async_trait]
impl Machine for AndroidHost {
    fn check(&self, request: &LeaseRequest) -> Result<(), String> {
        AndroidHost::check(self, request).map_err(|error| error.to_string())
    }

    async fn make(&self, request: &LeaseRequest, fill: Option<Fill>) -> Result<Made, String> {
        self.prepare(request, fill)
            .await
            .map_err(|error| error.to_string())
    }

    async fn start(&self, id: &str) -> Result<Measured, String> {
        let lease = self.power_on(id).await.map_err(|error| error.to_string())?;
        let session = self
            .open_session(id)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Measured {
            capabilities: session.capabilities(),
            gpu: lease.gpu,
            renderer: lease.renderer,
        })
    }

    async fn retire(&self) -> Result<(), String> {
        self.shut_down().await.map_err(|error| error.to_string())
    }

    fn is_empty(&self) -> bool {
        self.state() == HostState::Empty
    }

    fn backend(self: Arc<Self>) -> Arc<dyn DeviceBackend> {
        self
    }

    fn adb(self: Arc<Self>) -> Arc<dyn AdbHost> {
        Arc::new(WorkerAdb(self))
    }

    fn versions(&self) -> Vec<String> {
        let mut versions = tether_android_host::sdk::host_abi()
            .map(|abi| self.sdk().images(abi))
            .unwrap_or_default()
            .iter()
            .map(|image| format!("Android {} (API {})", image.version(), image.api))
            .collect::<Vec<_>>();
        versions.dedup();
        versions
    }

    fn screens(self: Arc<Self>) -> Option<(Arc<dyn DeviceScreens>, bool)> {
        // Android's own encoder, through the on-device program beside this one.
        let encodes = tether_android_host::reader::locate_dex().is_some();
        Some((Arc::new(Screens(self)), encodes))
    }
}

#[async_trait]
impl Machine for ContainerHost {
    fn check(&self, request: &LeaseRequest) -> Result<(), String> {
        ContainerHost::check(self, request).map_err(|error| error.to_string())
    }

    async fn make(&self, request: &LeaseRequest, fill: Option<Fill>) -> Result<Made, String> {
        if fill.is_some() {
            return Err("A saved device cannot start as a container.".into());
        }
        self.prepare(request)
            .await
            .map_err(|error| error.to_string())
    }

    async fn start(&self, id: &str) -> Result<Measured, String> {
        self.power_on(id).await.map_err(|error| error.to_string())?;
        let session = self
            .open_session(id)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Measured {
            capabilities: session.capabilities(),
            gpu: GpuMode::Software,
            renderer: self.renderer(id).await,
        })
    }

    async fn retire(&self) -> Result<(), String> {
        self.shut_down().await.map_err(|error| error.to_string())
    }

    fn is_empty(&self) -> bool {
        ContainerHost::is_empty(self)
    }

    fn backend(self: Arc<Self>) -> Arc<dyn DeviceBackend> {
        self
    }

    fn adb(self: Arc<Self>) -> Arc<dyn AdbHost> {
        Arc::new(WorkerAdb(self))
    }

    /// What it could make is not known before it is made.
    fn versions(&self) -> Vec<String> {
        Vec::new()
    }
}

/// What the baseline asks this machine for. Whoever has `adb` can become root in the guest and
/// take away rules that live there, so a machine that keeps the guest from its loopback with such
/// rules alone starts it without a network.
pub fn request(held: &Held, adb: bool) -> LeaseRequest {
    let (profile, image) = held.baseline.model_and_image();
    let hardware = held.baseline.hardware();
    let container = held.baseline.container().is_some();
    let mut usual = LeaseRequest::default();
    if container {
        usual.memory_mb = USUAL_MEMORY_MB;
    }
    LeaseRequest {
        image: Some(if container {
            image.to_owned()
        } else {
            image.trim_end_matches('/').replace('/', ";")
        }),
        profile: profile.to_owned(),
        memory_mb: hardware.memory_mb.unwrap_or(usual.memory_mb),
        cores: hardware.cores.map_or(usual.cores, u32::from),
        gpu: match hardware.gpu.as_deref() {
            Some("host") => Some(GpuMode::Hardware),
            Some("swiftshader_indirect") => Some(GpuMode::Software),
            _ => None,
        },
        block_network: adb && Isolation::of(false) == Isolation::Guest,
        ..usual
    }
}

/// The least this machine needs before it makes a device. The supervisor's own limits are stricter.
fn room(readings: &Readings, system: HostSystem) -> Result<(), String> {
    match (readings.free_disk_gb, readings.pressure) {
        (Some(disk), Some(_)) if disk < LEAST_DISK_GB => {
            Err("Free at least 4 GiB on the Fleet worker volume before trying again.".into())
        }
        (Some(_), Some(4)) => Err(system
            .says("The Mac is under critical memory pressure. Retry when memory is available.")
            .into_owned()),
        (Some(_), Some(_)) => Ok(()),
        _ => Err(
            "Could not verify available storage and memory pressure for the Fleet worker.".into(),
        ),
    }
}

type Read = Arc<dyn Fn() -> Readings + Send + Sync>;

/// A provider owns exactly one device. Android SDK requests and baseline files stay on
/// the Android side of this boundary.
#[derive(Clone)]
pub enum Provider {
    Android {
        held: Arc<Held>,
        machine: Arc<dyn Machine>,
    },
    X86Sim(Arc<Simulator>),
}

impl Provider {
    fn worker_backend(&self) -> WorkerBackend {
        match self {
            Self::Android { held, .. } if held.baseline.container().is_some() => {
                WorkerBackend::AndroidContainer
            }
            Self::Android { .. } => WorkerBackend::Avd,
            Self::X86Sim(_) => WorkerBackend::X86sim,
        }
    }

    fn guest(&self) -> Arc<dyn Guest> {
        match self {
            Self::Android { machine, .. } => machine.clone(),
            Self::X86Sim(sim) => sim.clone(),
        }
    }

    fn backend(&self) -> Arc<dyn DeviceBackend> {
        match self {
            Self::Android { machine, .. } => machine.clone().backend(),
            Self::X86Sim(sim) => Arc::new(super::x86sim::Backend(sim.clone())),
        }
    }

    fn crashed(&self, id: &str) -> bool {
        match self {
            Self::Android { machine, .. } => machine.crashed(id),
            Self::X86Sim(sim) => !sim.runs(id),
        }
    }

    async fn retire(&self) -> Result<(), String> {
        match self {
            Self::Android { machine, .. } => machine.retire().await,
            Self::X86Sim(sim) => sim.retire().await,
        }
    }
}

/// What one worker works with.
pub struct Worker {
    pub options: Options,
    pub token: String,
    pub provider: Provider,
    pub output: Arc<Output>,
    pub stops: Stops,
    /// The machine's memory pressure and free disk, now.
    pub read: Read,
    pub headers: Arc<HeaderFile>,
    /// What the hub hears about updates of this machine, and where a request of it goes.
    pub updates: Option<UpdateOptions>,
    /// Told of the hub's side once it is there. For tests, which have no hub.
    #[cfg(test)]
    pub linked: Option<tokio::sync::mpsc::UnboundedSender<Arc<Host>>>,
}

/// The events of one device, each with its place in the pool.
struct Story {
    output: Arc<Output>,
    generation: String,
    slot: String,
    device: Mutex<Option<String>>,
}

impl Story {
    fn say(&self, event: &str, message: &str, more: &[(&str, &str)]) {
        let device = self
            .device
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut fields = vec![
            ("worker_generation", self.generation.as_str()),
            ("pool_slot", self.slot.as_str()),
        ];
        if let Some(device) = &device {
            fields.push(("device", device));
        }
        fields.extend(more);
        self.output.emit(event, message, &fields);
    }

    fn stalled(&self) {
        self.say(
            "boot_stalled",
            "The device takes longer to start than usual.",
            &[("stage", "booting")],
        );
    }
}

/// Why an unused device is given up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    Drained,
    Pressure,
    Released,
    Crashed,
}

impl Cause {
    /// Its word in the `retired` event, one of the hub's
    /// [`RETIREMENTS`](tether_hub_link::device_events::RETIREMENTS).
    fn rule(self) -> &'static str {
        match self {
            Self::Drained => "drained",
            Self::Pressure => "memory_pressure",
            Self::Released => "released",
            Self::Crashed => "crashed",
        }
    }

    fn tell(self, story: &Story, system: HostSystem) {
        let (event, message) = match self {
            Self::Drained => (
                "worker_drained",
                "Retiring unused device during Fleet pool drain.",
            ),
            Self::Pressure => (
                "worker_pressure",
                "Retiring unused warm device under memory pressure.",
            ),
            Self::Released => (
                "worker_released",
                "Retiring unused device at the supervisor's request.",
            ),
            Self::Crashed => ("worker_crashed", "The device stopped running. Retiring it."),
        };
        story.say(event, &system.says(message), &[]);
    }
}

/// Decides whether a device nobody took yet has to go.
struct Lookout {
    warm: bool,
    answered: usize,
    asked: bool,
    down: u8,
}

impl Lookout {
    /// The cause, and the turn that a drain or a shortage of memory gives to one worker at a time;
    /// it lasts until the device is gone.
    fn look(
        &mut self,
        worker: &Worker,
        holds: &Holds,
        place: &PoolSlot,
        device: &str,
    ) -> Option<(Cause, Option<Permit>)> {
        let releases = worker.stops.releases();
        if releases != self.answered {
            self.answered = releases;
            self.asked = true;
        }
        if self.asked && holds.retire_unused() {
            return Some((Cause::Released, None));
        }
        // Two readings in a row, so that one odd answer costs nobody a device.
        self.down = if self.warm && worker.provider.crashed(device) {
            self.down + 1
        } else {
            0
        };
        if self.down >= 2 && holds.retire_unused() {
            return Some((Cause::Crashed, None));
        }
        let draining = || place.draining().unwrap_or(false);
        let limit = worker.options.warm_pressure;
        let pressed =
            || self.warm && ((worker.read)().pressure).is_some_and(|level| limit.reached(level));
        let cause = if draining() {
            Cause::Drained
        } else if pressed() {
            Cause::Pressure
        } else {
            return None;
        };
        let turn = place.pressure_lock().ok().flatten()?;
        // The worker before this one may have made the room that was missing.
        let still = if cause == Cause::Drained {
            draining()
        } else {
            pressed()
        };
        (still && holds.retire_unused()).then_some((cause, Some(turn)))
    }
}

/// One worker while it has a place in the pool.
struct Life {
    worker: Worker,
    /// Shared with the check before a claim. Only [`Life::end`] gives it back.
    place: Arc<PoolSlot>,
    story: Story,
    system: HostSystem,
    releases_before: usize,
    /// What a drain or a shortage of memory took; see [`Lookout::look`].
    turn: Option<Permit>,
    /// Why the device goes, when nobody took it.
    cause: Option<Cause>,
    /// Set only after new claims are impossible.
    usage: Option<WorkerUse>,
}

#[derive(Debug, PartialEq, Eq)]
struct WorkerUse {
    claimed: bool,
    unused_warm_ms: Option<u32>,
}

impl WorkerUse {
    fn closed(
        claimed: bool,
        prestarted: Option<tokio::time::Instant>,
        cause: Option<Cause>,
    ) -> Self {
        let unused_warm_ms = prestarted
            .filter(|_| !claimed && cause != Some(Cause::Crashed))
            .and_then(|start| start.elapsed().as_millis().try_into().ok());
        Self {
            claimed,
            unused_warm_ms,
        }
    }
}

/// Waits until a device may start ahead of a booking, before anything is reserved or made for it.
/// False when the worker is told to end meanwhile.
async fn may_start_ahead(worker: &Worker, system: HostSystem) -> Result<bool, String> {
    let mut stops = worker.stops.clone();
    let releases = stops.releases();
    let mut told = false;
    while let Some(reason) = worker.options.warm_blocker(&(worker.read)()) {
        if !std::mem::replace(&mut told, true) {
            let reason = system.says(&reason);
            worker.output.emit("warm_waiting", &reason, &[]);
        }
        tokio::select! {
            () = stops.wait() => return Ok(false),
            () = tokio::time::sleep(LOOK) => {}
        }
        // A release asked for meanwhile has nothing to give back: the worker just ends.
        if stops.releases() != releases || draining(&worker.options.pool)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Runs the worker's one device from its place in the pool to its end.
pub async fn live(worker: Worker) -> Result<(), String> {
    let system = HostSystem::here();
    let releases_before = worker.stops.releases();
    let platform = match &worker.provider {
        Provider::Android { held, machine } => {
            machine.check(&request(held, worker.options.adb))?;
            Platform::Android
        }
        Provider::X86Sim(_) => Platform::Ios,
    };
    if worker.options.warm && !may_start_ahead(&worker, system).await? {
        return Ok(());
    }
    room(&(worker.read)(), system)?;
    let options = &worker.options;
    let place = PoolSlot::reserve(&options.pool, &options.state, platform, options.warm)?;
    if let Err(problem) = place.verify_admission() {
        // Nothing has been made yet: only this worker's own untouched place goes back.
        place.release()?;
        return Err(problem);
    }
    let story = Story {
        output: worker.output.clone(),
        generation: place.generation.clone(),
        slot: place.number.to_string(),
        device: Mutex::default(),
    };
    story.say("pool_reserved", "Reserved local worker capacity.", &[]);
    let mut life = Life {
        worker,
        place: Arc::new(place),
        story,
        system,
        releases_before,
        turn: None,
        cause: None,
        usage: None,
    };
    let mut link = None;
    let lived = life.use_device(&mut link).await;
    let ended = life.end(lived.is_err()).await;
    if let Some(link) = link {
        link.event_outbox().drained(FLUSH).await;
        link.stop().await;
    }
    lived.and(ended)
}

impl Life {
    async fn use_device(&mut self, link: &mut Option<Connector>) -> Result<(), String> {
        let (mut row, screens) = match &self.worker.provider {
            Provider::Android { held, machine } => {
                let made = self.make(held, machine.as_ref()).await?;
                let mut device = made.descriptor;
                let measured = if self.worker.options.warm {
                    let Some(measured) = self.warm_up(machine.start(&device.id)).await? else {
                        return Ok(());
                    };
                    device.state = DeviceState::Booted;
                    Some(measured)
                } else {
                    None
                };
                let screens = self
                    .worker
                    .options
                    .screen
                    .then(|| machine.clone().screens())
                    .flatten();
                (
                    row(
                        &device,
                        &made.image,
                        &made.image.app_abis(),
                        measured.as_ref(),
                    ),
                    screens,
                )
            }
            Provider::X86Sim(sim) => {
                noticed(sim.create(), SLOW_CREATION, || {
                    self.story.say(
                        "creation_stalled",
                        "Creating the device takes unusually long.",
                        &[("stage", "create")],
                    );
                })
                .await?;
                self.provisioned(sim.device());
                let Some(row) = self.warm_up(sim.start()).await? else {
                    return Ok(());
                };
                (row, None)
            }
        };
        let prestarted = self.worker.options.warm.then(tokio::time::Instant::now);
        let id = row.id.clone();
        self.place.verify_admission()?;
        if self.worker.stops.requested() {
            return Ok(());
        }
        if screens.as_ref().is_some_and(|(_, encodes)| *encodes) {
            row.capabilities.insert(SCREEN_H264);
        }
        let screens = screens.map(|(screens, _)| screens);
        let watch = LoadWatch::start(SystemLoad::shared(), LOAD_INTERVAL);
        let holds = self.holds(&id, watch.clone());
        let host = self.host(holds.clone(), row, screens)?;
        let config = self.config(watch).await?;
        // Subscribed before anybody can take the device.
        let mut standing = holds.standing();
        self.story.output.emit(
            "started",
            &self
                .system
                .says("Fleet automation only. This Mac will disconnect after one device lease."),
            &[],
        );
        if let Some(idle) = self.worker.options.idle {
            self.story.output.emit(
                "waiting",
                &format!(
                    "Unused worker will retire after {} seconds.",
                    idle.as_secs()
                ),
                &[],
            );
        }
        let connector =
            link.insert(Connector::start(config, host.clone()).map_err(|error| error.to_string())?);
        let outbox = connector.event_outbox();
        // The supervisor has no link of its own: one worker of the pool takes its events along.
        outbox.carry(Spool::of_pool(&self.worker.options.pool));
        self.story.output.link(outbox);
        #[cfg(test)]
        if let Some(linked) = &self.worker.linked {
            let _ = linked.send(host);
        }

        let mut lookout = Lookout {
            warm: self.worker.options.warm,
            answered: self.releases_before,
            asked: false,
            down: 0,
        };
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Tokio's clock, which the tick above runs on.
        let mut looked = tokio::time::Instant::now();
        let mut starting = None::<tokio::time::Instant>;
        let mut told_slow = false;
        let mut claimed = false;
        let loss = async {
            match &self.worker.provider {
                Provider::X86Sim(sim) => sim.wait_for_loss(Duration::from_secs(10)).await,
                Provider::Android { .. } => std::future::pending().await,
            }
        };
        tokio::pin!(loss);
        let mut stops = self.worker.stops.clone();
        loop {
            tokio::select! {
                // A stop wins over a lease that begins in the same moment: its agent is told that
                // the device is gone, and gets another one.
                biased;
                () = stops.wait() => break,
                _ = standing.changed() => {
                    let now = *standing.borrow_and_update();
                    connector.devices_changed();
                    if now.claimed && !std::mem::replace(&mut claimed, true) {
                        self.story.say(
                            "claimed",
                            "A lease started on the disposable device.",
                            &[],
                        );
                    }
                    if now.over {
                        if now.crashed {
                            self.cause = Some(Cause::Crashed);
                            Cause::Crashed.tell(&self.story, self.system);
                        }
                        break;
                    }
                }
                () = &mut loss => {
                    holds.end();
                    self.story.say("worker_crashed", "The simulator stopped responding. Retiring it.", &[]);
                    self.cause = Some(Cause::Crashed);
                    break;
                }
                _ = second.tick() => {
                    let now = tokio::time::Instant::now();
                    holds.tick(now.into_std());
                    // A device that starts for its agent has no other clock.
                    if holds.starting() {
                        let since = *starting.get_or_insert(now);
                        if now >= since + SLOW_START && !std::mem::replace(&mut told_slow, true) {
                            self.story.stalled();
                        }
                    } else {
                        starting = None;
                        told_slow = false;
                    }
                    if !claimed && now >= looked + LOOK {
                        looked = now;
                        if let Some((cause, turn)) =
                            lookout.look(&self.worker, &holds, &self.place, &id)
                        {
                            self.turn = turn;
                            self.cause = Some(cause);
                            cause.tell(&self.story, self.system);
                            break;
                        }
                    }
                }
            }
        }
        if claimed && !stops.requested() {
            tokio::select! {
                () = stops.wait() => {}
                () = tokio::time::sleep(LAST_WORDS) => {}
            }
        }
        // From here nobody gets the device, and the hub is told so before it goes.
        holds.end();
        // A claim can win at the same instant as a stop, before the select loop
        // sees it. The sealed hold still knows that it happened.
        self.usage = Some(WorkerUse::closed(
            standing.borrow().claimed,
            prestarted,
            self.cause,
        ));
        connector.devices_changed();
        Ok(())
    }

    async fn make(&self, held: &Arc<Held>, machine: &dyn Machine) -> Result<Made, String> {
        let request = request(held, self.worker.options.adb);
        let copied = Arc::new(Mutex::new(None));
        let fill: Option<Fill> = held.baseline.image().map(|_| {
            let (held, copied) = (held.clone(), copied.clone());
            Box::new(move |folder: &Path| -> Result<(), String> {
                let copy = held.copy_to(folder, false)?;
                *copied.lock().unwrap_or_else(|error| error.into_inner()) = Some(copy);
                Ok(())
            }) as Fill
        });
        let made = noticed(machine.make(&request, fill), SLOW_CREATION, || {
            self.story.say(
                "creation_stalled",
                "Creating the device takes unusually long.",
                &[("stage", "create")],
            );
        })
        .await?;
        if let Some(copy) = copied
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            self.story.say(
                "baseline_copied",
                if copy.cloned {
                    "Copied the saved device."
                } else {
                    "Copied every file of the saved device: this volume cannot clone files."
                },
                &[
                    ("copy_ms", &copy.ms.to_string()),
                    ("cloned", if copy.cloned { "true" } else { "false" }),
                ],
            );
        }
        self.provisioned(&made.descriptor);
        Ok(made)
    }

    fn provisioned(&self, device: &tether_core::model::DeviceDescriptor) {
        *self
            .story
            .device
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(device.id.clone());
        self.story.say(
            "provisioned",
            &format!("Created {} ({}).", device.name, device.id),
            &[],
        );
    }

    /// Starts the device in its turn; `None` when the worker was stopped meanwhile.
    async fn warm_up<T>(
        &self,
        start: impl Future<Output = Result<T, String>>,
    ) -> Result<Option<T>, String> {
        let mut stops = self.worker.stops.clone();
        let queued = Instant::now();
        let turn = tokio::select! {
            biased;
            () = stops.wait() => return Ok(None),
            turn = self.place.warm_boot() => turn?,
        };
        let began = Instant::now();
        tokio::pin!(start);
        let mut slow = std::pin::pin!(tokio::time::sleep(SLOW_START));
        let mut told = false;
        let measured = loop {
            tokio::select! {
                // The end gives up the start and waits for it.
                () = stops.wait() => return Ok(None),
                measured = &mut start => break measured?,
                () = &mut slow, if !told => {
                    told = true;
                    self.story.stalled();
                }
            }
        };
        drop(turn);
        self.story.say(
            "warmed",
            "Disposable device booted.",
            &[
                ("wait_ms", &(began - queued).as_millis().to_string()),
                ("boot_ms", &began.elapsed().as_millis().to_string()),
            ],
        );
        Ok(Some(measured))
    }

    fn holds(&self, device: &str, watch: Arc<LoadWatch>) -> Arc<Holds> {
        let options = &self.worker.options;
        let (place, read, system) = (self.place.clone(), self.worker.read.clone(), self.system);
        let (machine, warm, id) = (
            self.worker.provider.guest(),
            options.warm,
            device.to_owned(),
        );
        Holds::new(Parts {
            device: device.to_owned(),
            system: self.system,
            guest: self.worker.provider.guest(),
            load: Box::new(move || watch.latest(LOAD_FRESH_FOR).map(|reading| reading.report)),
            ready: Box::new(move || {
                place.verify_admission().is_ok()
                    && room(&read(), system).is_ok()
                    && (!warm || machine.runs(&id))
            }),
            rules: Rules {
                grace: DEFAULT_GRACE,
                load_limit: options.load_limit,
                memory_limit: options.memory_limit,
                max_lease: options.max_lease,
            },
            idle: options.idle,
        })
    }

    fn host(
        &self,
        holds: Arc<Holds>,
        device: DeviceSummary,
        screens: Option<Arc<dyn DeviceScreens>>,
    ) -> Result<Arc<Host>, String> {
        let worker = &self.worker;
        let files = private(&worker.options.state, FILES)?;
        let mut tools = ToolHost::new(
            DeviceRegistry::new(vec![worker.provider.backend()]),
            Arc::new(Approvals {
                allowed: worker.options.allowed.clone(),
                output: worker.output.clone(),
            }),
            Arc::new(NoObserver),
        );
        // The hub's circuit is the only way to the device.
        tools.holds = Some(Arc::new(NoLocalAgents));
        tools.headless = true;
        tools.reviews = Arc::new(ReviewStore::new(files.join("Reviews")));
        tools.paths = HostPaths::for_home(files);
        let (adb, runtimes, baselines) = match &worker.provider {
            Provider::Android { held, machine } => (
                worker.options.adb.then(|| machine.clone().adb()),
                machine.versions(),
                Some((
                    worker.options.pool.clone(),
                    Reporter::new(
                        worker.options.pool.clone(),
                        Some(held.baseline.clone()),
                        android_sdk(),
                    ),
                )),
            ),
            Provider::X86Sim(sim) => (None, vec![format!("iOS {}", sim.device().os_version)], None),
        };
        Ok(Host::new(HostParts {
            system: self.system,
            hub: worker.options.hub.clone(),
            holds,
            tools: Arc::new(tools),
            adb,
            preparation: WorkerPreparation {
                generation: self.place.generation.clone(),
                device: device.id.clone(),
                backend: worker.provider.worker_backend(),
                prestarted: worker.options.warm,
            },
            device,
            leases: private(&worker.options.state, LEASES)?,
            runtimes,
            baselines,
            screens,
            output: worker.output.clone(),
        }))
    }

    async fn config(&self, watch: Arc<LoadWatch>) -> Result<ConnectorConfig, String> {
        // The link wants the address of a page. This machine has none and the hub offers none for
        // it, so whatever connects is let go at once.
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| "Cannot listen on this machine's own address.")?;
        let page = listener
            .local_addr()
            .map_err(|_| "Cannot listen on this machine's own address.")?;
        tokio::spawn(async move {
            while let Ok((connection, _)) = listener.accept().await {
                drop(connection);
            }
        });
        let mut config = ConnectorConfig::new(
            self.worker.options.hub.clone(),
            self.worker.token.clone(),
            page,
        );
        config.load_watch = Some(watch);
        config.sessions = true;
        config.reports_events = true;
        config.system = self.system;
        config.service_headers = self.worker.headers.clone();
        config.updates = self.worker.updates.clone();
        Ok(config)
    }

    /// The one way out: the device goes, then its place, and only in that order.
    async fn end(&mut self, failed: bool) -> Result<(), String> {
        let device = self
            .story
            .device
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if device.is_some() {
            self.story
                .say("retiring", "Deleting the disposable device.", &[]);
        }
        let mut gone = noticed(self.worker.provider.retire(), SLOW_CLEANUP, || {
            self.story.say(
                "cleanup_stalled",
                "Deleting the device takes unusually long.",
                &[("stage", "delete")],
            );
        })
        .await;
        if gone.is_ok() {
            gone = self.place.release();
        }
        self.turn = None;
        match (&gone, device) {
            (Ok(()), Some(device)) => {
                // The files a tool kept for its agent are nobody's any more.
                let _ = std::fs::remove_dir_all(self.worker.options.state.join(FILES));
                let mut fields = Vec::new();
                if let Some(cause) = self.cause {
                    fields.push(("rule", cause.rule()));
                }
                let unused = self
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.unused_warm_ms)
                    .map(|ms| ms.to_string());
                if let Some(usage) = &self.usage {
                    fields.push(("worker_claimed", if usage.claimed { "1" } else { "0" }));
                }
                if let Some(ms) = &unused {
                    fields.push(("unused_warm_ms", ms));
                }
                self.story
                    .say("retired", &format!("Deleted {device}."), &fields);
            }
            (Ok(()), None) => {
                // No device was provisioned. Only report the place returned once
                // cleanup and release both succeeded, even when creation failed.
                let fields: &[(&str, &str)] = if failed {
                    &[("rule", "creation_failed")]
                } else {
                    &[]
                };
                self.story
                    .say("slot_closed", "Released the unused worker slot.", fields);
            }
            (Err(_), _) => self.story.say(
                "cleanup_unconfirmed",
                "Worker retirement unconfirmed. Inspect private state and any pool slot.",
                &[],
            ),
        }
        gone
    }
}

/// Waits for `work` as long as it takes, and calls `slow` once when `limit` is over before.
pub(super) async fn noticed<T>(
    work: impl Future<Output = T>,
    limit: Duration,
    slow: impl FnOnce(),
) -> T {
    let mut work = std::pin::pin!(work);
    match tokio::time::timeout(limit, work.as_mut()).await {
        Ok(done) => done,
        Err(_) => {
            slow();
            work.await
        }
    }
}

fn private(state: &Path, name: &str) -> Result<PathBuf, String> {
    let folder = state.join(name);
    store::ensure_dir(&folder)?;
    Ok(folder)
}

/// Removes what the tools of an earlier device kept, when its worker did not get to it.
pub fn forget_files(state: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(state.join(FILES)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err("Cannot remove the files of an earlier device.".into())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod observation_tests {
    use super::{Cause, Duration, WorkerUse};

    #[tokio::test]
    async fn worker_usage_does_not_count_a_claim_that_beats_the_stop_as_unused() {
        use super::super::hold::{Holds, tests::parts};
        use tether_device_agent::{AgentHost, HoldAnswer, HoldRequest};
        let holds = Holds::new(parts());
        let standing = holds.standing();
        let begun = Some(tokio::time::Instant::now());
        // The select loop has not read the claim notification when the stop wins.
        assert_eq!(
            holds
                .access("d".into(), "a".into(), HoldRequest::Claim)
                .await,
            HoldAnswer::Granted
        );
        holds.end();
        let usage = WorkerUse::closed(standing.borrow().claimed, begun, None);
        assert!(usage.claimed);
        assert_eq!(usage.unused_warm_ms, None);
    }

    #[tokio::test(start_paused = true)]
    async fn worker_usage_excludes_claimed_cold_lost_and_overflowing_intervals() {
        let began = Some(tokio::time::Instant::now());
        assert_eq!(
            WorkerUse::closed(false, began, None).unused_warm_ms,
            Some(0)
        );
        tokio::time::advance(Duration::from_millis(725)).await;
        assert_eq!(
            WorkerUse::closed(false, began, Some(Cause::Drained)).unused_warm_ms,
            Some(725)
        );
        assert_eq!(WorkerUse::closed(true, began, None).unused_warm_ms, None);
        assert_eq!(WorkerUse::closed(false, None, None).unused_warm_ms, None);
        assert_eq!(
            WorkerUse::closed(false, began, Some(Cause::Crashed)).unused_warm_ms,
            None
        );
        tokio::time::advance(Duration::from_millis(u64::from(u32::MAX))).await;
        assert_eq!(WorkerUse::closed(false, began, None).unused_warm_ms, None);
    }
}
