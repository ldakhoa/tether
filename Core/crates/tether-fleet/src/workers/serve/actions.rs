//! What a hub learns of this worker and may ask of it: one device, one agent at a time, once.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tether_android_host::avd::GpuMode;
use tether_android_host::sdk::SystemImage;
use tether_core::model::{Capabilities, DeviceDescriptor, DeviceState};
use tether_core::tools::ToolHost;
use tether_device_agent::{AdbHost, DeviceScreens, Opening, device_capabilities};
use tether_hub_link::agent::DeviceAgent;
use tether_hub_link::baseline::report::{Report, Reporter};
use tether_hub_link::capacity::{MacCapacity, PlatformCapacity, START_SECONDS};
use tether_hub_link::connector::{FleetAdmission, HostActions, LinkStatus};
use tether_hub_link::device_traits::{
    DeviceTraits, GPU_SOFTWARE, ModelSource, RETENTION_DISCARDED, gpu_of_renderer, model_key,
};
use tether_hub_link::lease::Feature;
use tether_hub_link::lease::scope::LeaseConfig;
use tether_hub_link::protocol::{
    DeviceSummary, HostEvent, MemberRef, RuntimeInventory, SessionTarget, WorkerPreparation,
};
use tether_hub_link::system::HostSystem;
use tether_hub_link::watch::FrameSize;

use super::events::Output;
use super::hold::Holds;

const NO_PAIRING: &str = "This Mac serves automation only, so nobody can pair a browser with it.";
const NO_SESSIONS: &str = "This Mac serves automation only. End the agent's lease instead.";
const NOT_CLEAN: &str = "The device of this worker could not be stopped or deleted.";

/// What the worker knows of its device once it runs. A device that has not started says nothing
/// of it: the hub takes a row that changes for another device.
#[derive(Debug)]
pub struct Measured {
    pub capabilities: Capabilities,
    pub gpu: GpuMode,
    /// What the guest says it draws with.
    pub renderer: Option<String>,
}

/// What every session of this host's emulators can do, whatever else the emulator offers.
fn always() -> Capabilities {
    use Capabilities as C;
    [
        C::TOUCH,
        C::KEYBOARD,
        C::HARDWARE_BUTTONS,
        C::UI_TREE,
        C::APPS,
        C::OPEN_URL,
        C::SYSTEM_ACTIONS,
        C::LOGS,
        C::ROTATION,
        C::SETTINGS,
        C::DIAGNOSTIC_REPORTS,
    ]
    .into_iter()
    .fold(C::DISPLAY, |all, one| all | one)
}

/// What was read of this device: its image's architectures, the one the processor runs first, and
/// once it runs, how it draws. The device is deleted after its lease.
fn traits(
    device: &DeviceDescriptor,
    image: &SystemImage,
    app_abis: &[String],
    measured: Option<&Measured>,
) -> DeviceTraits {
    let own = app_abis.iter().filter(|abi| **abi == image.abi);
    let others = app_abis.iter().filter(|abi| **abi != image.abi);
    DeviceTraits {
        abi: own.chain(others).cloned().collect(),
        // An emulator told to use the GPU may still draw on the processor, and its guest says so.
        gpu: measured
            .and_then(|known| match known.gpu {
                GpuMode::Software => Some(GPU_SOFTWARE),
                GpuMode::Hardware => gpu_of_renderer(known.renderer.as_deref()?),
            })
            .map(str::to_owned),
        form: None,
        model_key: model_key(ModelSource::Android {
            maker: None,
            model: &device.model_name,
            form: None,
        }),
        retention: Some(RETENTION_DISCARDED.to_owned()),
    }
}

/// The row of the worker's device. Only its state and its session change while it lives.
pub fn row(
    device: &DeviceDescriptor,
    image: &SystemImage,
    app_abis: &[String],
    measured: Option<&Measured>,
) -> DeviceSummary {
    let traits = traits(device, image, app_abis, measured);
    let mut capabilities =
        device_capabilities(measured.map_or_else(always, |known| known.capabilities));
    if let Some(name) = traits.abi_capability() {
        capabilities.insert(name);
    }
    DeviceSummary {
        id: device.id.clone(),
        name: device.name.clone(),
        kind: device.kind.as_str().into(),
        platform: device.platform.as_str().into(),
        os_version: Some(device.os_version.clone()),
        service_tier: None,
        // The protocol drops an image whose name is no public one.
        worker_image: Some(format!("{}.{}.{}", image.platform, image.tag, image.abi)),
        capabilities,
        state: device.state.as_str().into(),
        session: None,
        start: None,
        model: Some(device.model_name.clone()),
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits,
    }
}

/// Turns the states of the link into the few lines worth a supervisor's or a person's time.
#[derive(Default)]
struct Told {
    joining: bool,
    joined: bool,
    loss: bool,
    refusal: Option<String>,
}

type Line = (&'static str, String, Vec<(&'static str, String)>);

impl Told {
    fn next(&mut self, status: LinkStatus, hub: &str) -> Option<Line> {
        let mut fields = vec![("hub", hub.to_owned())];
        let seconds = |wait: Duration| ("retry_in_seconds", wait.as_secs_f64().round().to_string());
        let (event, message) = match status {
            LinkStatus::Connecting => {
                if std::mem::replace(&mut self.joining, true) {
                    return None;
                }
                ("hub_connecting", format!("Joining the fleet hub at {hub}…"))
            }
            LinkStatus::Connected { host_id, host_name } => {
                self.loss = false;
                self.refusal = None;
                let again = if std::mem::replace(&mut self.joined, true) {
                    " again,"
                } else {
                    ""
                };
                let message = format!("Joined the fleet hub at {hub}{again} as {host_name}.");
                fields.extend([("host_id", host_id), ("host_name", host_name)]);
                ("hub_connected", message)
            }
            LinkStatus::Disconnected { reason, retry_in } => {
                if std::mem::replace(&mut self.loss, true) {
                    return None;
                }
                let verb = if self.joined { "Lost" } else { "Cannot reach" };
                let message = format!("{verb} the fleet hub at {hub}: {reason} Trying again.");
                fields.extend([("reason", reason), seconds(retry_in)]);
                ("hub_reconnecting", message)
            }
            LinkStatus::Rejected { reason, retry_in } => {
                self.loss = true;
                if self.refusal.as_ref() == Some(&reason) {
                    return None;
                }
                self.refusal = Some(reason.clone());
                let message = format!(
                    "The fleet hub at {hub} refused this worker: {reason} It asks the hub again \
                     every few minutes."
                );
                fields.extend([("reason", reason), seconds(retry_in)]);
                ("hub_refused", message)
            }
            LinkStatus::Stopped if self.joined => {
                ("hub_stopped", format!("Left the fleet hub at {hub}."))
            }
            LinkStatus::Stopped => return None,
        };
        Some((event, message, fields))
    }
}

/// The hub's side of this worker.
pub struct Host {
    pub system: HostSystem,
    pub hub: String,
    pub holds: Arc<Holds>,
    pub tools: Arc<ToolHost>,
    /// The way to the device's adb, when this machine's owner lets agents use it.
    pub adb: Option<Arc<dyn AdbHost>>,
    pub device: DeviceSummary,
    pub preparation: WorkerPreparation,
    /// Where the holds are written down, so a build cut off by a crash is known afterwards.
    pub leases: PathBuf,
    /// The runtimes this worker can report to the hub.
    pub runtimes: Vec<String>,
    /// The pool and who reports its saved devices and recipes, for a worker of a pool that has
    /// them.
    pub baselines: Option<(PathBuf, Arc<Mutex<Reporter>>)>,
    /// The device's live screen, when the operator lets its holder have it.
    pub screens: Option<Arc<dyn DeviceScreens>>,
    pub output: Arc<Output>,
    told: Mutex<Told>,
}

/// What [`Host::new`] takes; the fields are those of [`Host`].
pub struct Parts {
    pub system: HostSystem,
    pub hub: String,
    pub holds: Arc<Holds>,
    pub tools: Arc<ToolHost>,
    /// The way to the device's adb, when this machine's owner lets agents use it.
    pub adb: Option<Arc<dyn AdbHost>>,
    pub device: DeviceSummary,
    pub preparation: WorkerPreparation,
    pub leases: PathBuf,
    pub runtimes: Vec<String>,
    pub baselines: Option<(PathBuf, Reporter)>,
    pub screens: Option<Arc<dyn DeviceScreens>>,
    pub output: Arc<Output>,
}

impl Host {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new(Self {
            system: parts.system,
            hub: parts.hub,
            holds: parts.holds,
            tools: parts.tools,
            adb: parts.adb,
            device: parts.device,
            preparation: parts.preparation,
            leases: parts.leases,
            runtimes: parts.runtimes,
            baselines: parts
                .baselines
                .map(|(pool, reporter)| (pool, Arc::new(Mutex::new(reporter)))),
            screens: parts.screens,
            output: parts.output,
            told: Mutex::default(),
        })
    }

    async fn state(&self) -> Option<DeviceState> {
        self.tools
            .registry
            .devices(false)
            .await
            .into_iter()
            .find(|device| device.id == self.device.id)
            .map(|device| device.state)
    }

    fn says(&self, sentence: &str) -> String {
        self.system.says(sentence).into_owned()
    }
}

#[async_trait]
impl HostActions for Host {
    fn link_status_changed(&self, status: LinkStatus) {
        let line = self
            .told
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .next(status, &self.hub);
        if let Some((event, message, fields)) = line {
            let fields = fields
                .iter()
                .map(|(name, value)| (*name, value.as_str()))
                .collect::<Vec<_>>();
            self.output.emit(event, &message, &fields);
        }
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        true
    }

    fn single_use(&self) -> bool {
        true
    }

    fn worker_preparation(&self) -> Option<WorkerPreparation> {
        Some(self.preparation.clone())
    }

    fn reports_traits(&self) -> bool {
        true
    }

    fn agent(&self, device: String, size: FrameSize) -> Option<Arc<dyn DeviceAgent>> {
        tether_device_agent::open(Opening {
            host: self.holds.clone(),
            tools: self.tools.clone(),
            device,
            watch_size: size,
            lab: None,
            watching: true,
            unattended: true,
            ports: None,
            adb: self.adb.clone(),
            start_seconds: START_SECONDS,
            folder: self.leases.clone(),
            // Commands sign in to the emulator with an adb key, and the worker's own stays here.
            shell: None,
            screens: self.screens.clone(),
        })
    }

    /// Holds are written down. The live screen and adb are there when this machine's owner allows
    /// them. Files, ports, commands and egress of the device are not offered here, so the hub
    /// refuses a client that asks for them before it gets this device.
    fn lease(&self) -> Option<LeaseConfig> {
        let screen = self.screens.iter().map(|_| Feature::Screen);
        let adb = self.adb.iter().map(|_| Feature::Adb);
        Some(LeaseConfig {
            folder: self.leases.clone(),
            features: screen.chain(adb).collect(),
            ports: None,
            keep_free: tether_hub_link::lease::MIN_FREE_BYTES,
        })
    }

    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err(self.says(NO_PAIRING))
    }

    async fn end_session(&self, _: &str, _: &str) -> Result<(), String> {
        Err(self.says(NO_SESSIONS))
    }

    async fn end_reported_session(&self, _: &str, _: &str, _: SessionTarget) -> Result<(), String> {
        Err(self.says(NO_SESSIONS))
    }

    /// The one device while an agent can have it or has it, then none.
    async fn devices(&self) -> Vec<DeviceSummary> {
        let state = self.state().await;
        // Checking the session can itself discover an exit and end the hold. Check
        // standing last so this very report cannot offer the device again.
        let session = self.holds.session();
        if self.holds.standing().borrow().over {
            return Vec::new();
        }
        let (state, unavailable_reason) = match state {
            Some(state) => (state, None),
            None => (DeviceState::Unavailable, Some(NOT_CLEAN.to_owned())),
        };
        vec![DeviceSummary {
            state: state.as_str().into(),
            unavailable_reason,
            session,
            ..self.device.clone()
        }]
    }

    async fn capacity(&self) -> Option<MacCapacity> {
        let state = self.state().await;
        let running = matches!(
            state,
            Some(DeviceState::Booted | DeviceState::ShuttingDown) | None
        );
        let starting = !running && (state == Some(DeviceState::Booting) || self.holds.starting());
        let mut capacity = MacCapacity {
            android: PlatformCapacity {
                running: running.into(),
                starting: starting.into(),
                limit: Some(1),
                agents: (running && self.holds.session().is_some()).into(),
                ..Default::default()
            },
            ios: PlatformCapacity {
                limit: Some(0),
                ..Default::default()
            },
            ..Default::default()
        };
        if self.device.kind == "simulator" {
            std::mem::swap(&mut capacity.android, &mut capacity.ios);
        }
        Some(capacity)
    }

    fn reports_runtimes(&self) -> bool {
        true
    }

    async fn runtimes(&self) -> Option<RuntimeInventory> {
        Some(RuntimeInventory {
            available: self.runtimes.clone(),
            missing: Vec::new(),
        })
    }

    fn reports_baselines(&self) -> bool {
        self.baselines.is_some()
    }

    fn baseline_pool(&self) -> Option<PathBuf> {
        self.baselines.as_ref().map(|(pool, _)| pool.clone())
    }

    async fn baselines(&self) -> Option<(Report, Vec<HostEvent>)> {
        let (_, reporter) = self.baselines.clone()?;
        tokio::task::spawn_blocking(move || {
            reporter
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .read()
        })
        .await
        .ok()
    }

    async fn session_grace(&self, grace: Duration) {
        self.holds.set_grace(grace);
    }

    async fn admission(&self, settings: FleetAdmission) {
        self.holds.set_load_limit(settings.load_limit_percent);
    }
}

#[cfg(test)]
mod tests {
    use super::super::events::tests::recorded;
    use super::super::hold::{self, NoLocalAgents};
    use super::*;
    use std::path::Path;
    use tether_core::device::DeviceRegistry;
    use tether_core::host::NoObserver;
    use tether_core::model::{DeviceKind, DevicePlatform, SimulatorDetails};
    use tether_core::testing::FakeBackend;
    use tether_device_agent::{HoldAnswer, HoldRequest};
    use tether_hub_link::device_filter::{ARM64_ONLY, X86_ONLY};
    use tether_hub_link::device_traits::GPU_HARDWARE;

    fn descriptor(state: DeviceState) -> DeviceDescriptor {
        DeviceDescriptor {
            id: "d".into(),
            name: "Pixel 9 (Android 15)".into(),
            kind: DeviceKind::Emulator,
            platform: DevicePlatform::Android,
            os_version: "15".into(),
            model_name: "Pixel 9".into(),
            model_identifier: None,
            state,
            backend_id: "android-host".into(),
            unavailability_reason: None,
            simulator: SimulatorDetails::default(),
        }
    }

    fn image(abi: &str) -> SystemImage {
        SystemImage {
            api: 35,
            platform: "android-35".into(),
            tag: "google_apis".into(),
            abi: abi.into(),
            folder: "/opt/android".into(),
            tag_display: None,
        }
    }

    fn host(devices: Vec<DeviceDescriptor>, folder: &Path) -> Arc<Host> {
        host_with(devices, folder, hold::tests::parts())
    }

    fn host_with(devices: Vec<DeviceDescriptor>, folder: &Path, holds: hold::Parts) -> Arc<Host> {
        let (output, _) = recorded();
        let mut tools = ToolHost::new(
            DeviceRegistry::new(vec![Arc::new(FakeBackend::with_devices(
                "android-host",
                devices,
            ))]),
            Arc::new(super::super::approvals::Approvals {
                allowed: Default::default(),
                output: output.clone(),
            }),
            Arc::new(NoObserver),
        );
        tools.holds = Some(Arc::new(NoLocalAgents));
        Host::new(Parts {
            system: HostSystem::LinuxX86,
            hub: "https://fleet.example.com".into(),
            holds: Holds::new(holds),
            tools: Arc::new(tools),
            adb: None,
            preparation: WorkerPreparation {
                generation: uuid::Uuid::new_v4().to_string(),
                device: "d".into(),
                backend: tether_hub_link::protocol::WorkerBackend::Avd,
                prestarted: false,
            },
            device: row(
                &descriptor(DeviceState::Shutdown),
                &image("x86_64"),
                &["x86_64".into()],
                None,
            ),
            leases: folder.join("leases"),
            runtimes: vec!["Android 15".into()],
            baselines: None,
            screens: None,
            output,
        })
    }

    #[test]
    fn the_row_says_what_was_measured_and_no_more() {
        let has = |row: &DeviceSummary, name: &str| row.capabilities.contains(name);
        let off = descriptor(DeviceState::Shutdown);
        let x86 = ["x86_64".to_owned()];
        let cold = row(&off, &image("x86_64"), &x86, None);
        assert_eq!(
            cold.worker_image.as_deref(),
            Some("android-35.google_apis.x86_64")
        );
        assert!(has(&cold, X86_ONLY) && !has(&cold, ARM64_ONLY));
        assert_eq!(
            serde_json::to_value(&cold.traits).unwrap(),
            serde_json::json!({"abi": ["x86_64"], "model_key": "google/pixel-9",
                "retention": "discarded"})
        );
        assert!(has(&cold, "ui_tree") && !has(&cold, "multi_touch"));

        let both = ["arm64-v8a".to_owned(), "x86_64".to_owned()];
        let translating = row(&off, &image("x86_64"), &both, None);
        assert!(!has(&translating, X86_ONLY) && !has(&translating, ARM64_ONLY));
        assert_eq!(translating.traits.abi, ["x86_64", "arm64-v8a"]);

        let warm = |gpu, renderer: &str| {
            row(
                &descriptor(DeviceState::Booted),
                &image("arm64-v8a"),
                &["arm64-v8a".into()],
                Some(&Measured {
                    capabilities: Capabilities::DISPLAY | Capabilities::MULTI_TOUCH,
                    gpu,
                    renderer: Some(renderer.into()),
                }),
            )
        };
        let real = warm(GpuMode::Hardware, "GLES: NVIDIA");
        assert!(has(&real, "multi_touch") && has(&real, ARM64_ONLY));
        assert_eq!(real.traits.gpu.as_deref(), Some(GPU_HARDWARE));
        // The hub takes both rows for one device: its graphics were not known before it ran.
        assert!(real.traits.compatible(&DeviceTraits {
            gpu: None,
            ..real.traits.clone()
        }));
        // Told to use the GPU, and yet it does not.
        let fallen_back = warm(GpuMode::Hardware, "GLES: Google (SwiftShader)");
        assert_eq!(fallen_back.traits.gpu.as_deref(), Some(GPU_SOFTWARE));
        let told = warm(GpuMode::Software, "x");
        assert_eq!(told.traits.gpu.as_deref(), Some(GPU_SOFTWARE));
    }

    #[tokio::test]
    async fn the_hub_sees_one_device_until_its_lease_ended() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(vec![descriptor(DeviceState::Shutdown)], folder.path());
        let rows = host.devices().await;
        assert_eq!((rows.len(), rows[0].state.as_str()), (1, "shutdown"));
        assert!(rows[0].session.is_none());
        let capacity = host.capacity().await.unwrap();
        assert_eq!(capacity.next_start(true, (0, 0)), None);
        assert!(
            capacity.next_start(false, (0, 0)).is_some(),
            "no simulators here"
        );

        assert_eq!(host.holds.ask("a", HoldRequest::Claim), HoldAnswer::Granted);
        let held = host.devices().await;
        assert!(held[0].session.is_some());
        assert_eq!(held[0].capabilities, rows[0].capabilities);
        host.holds.end();
        assert!(host.devices().await.is_empty());
    }

    #[tokio::test]
    async fn the_inventory_that_detects_a_held_exit_never_offers_the_device_again() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use tether_device_agent::AgentHost;

        struct Guest(AtomicBool);
        impl hold::Guest for Guest {
            fn runs(&self, _: &str) -> bool {
                false
            }
            fn is_off(&self, _: &str) -> bool {
                !self.0.load(SeqCst)
            }
            fn crashed(&self, _: &str) -> bool {
                self.0.load(SeqCst)
            }
        }

        for release_first in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let guest = Arc::new(Guest(AtomicBool::new(false)));
            let mut parts = hold::tests::parts();
            parts.guest = guest.clone();
            let host = host_with(
                vec![descriptor(DeviceState::Shutdown)],
                folder.path(),
                parts,
            );
            let ask = |request| host.holds.ask("a", request);
            assert_eq!(ask(HoldRequest::Claim), HoldAnswer::Granted);
            assert_eq!(ask(HoldRequest::BeginFlowStart), HoldAnswer::Granted);
            assert!(host.devices().await[0].session.is_some());
            assert_eq!(host.capacity().await.unwrap().android.starting, 1);
            if release_first {
                host.holds.release("d".into(), "a".into()).await;
            }
            // No tick, renewal or capacity read has seen the exit yet.
            guest.0.store(true, SeqCst);
            assert!(host.devices().await.is_empty());
            let standing = *host.holds.standing().borrow();
            assert!(standing.claimed && standing.over);
            assert_eq!(standing.crashed, !release_first);
            let capacity = host.capacity().await.unwrap().android;
            assert_eq!(
                (capacity.starting, capacity.agents, capacity.limit),
                (0, 0, Some(1))
            );
            guest.0.store(false, SeqCst);
            assert!(matches!(
                ask(HoldRequest::Renew),
                HoldAnswer::Refused { .. }
            ));
            assert!(matches!(
                ask(HoldRequest::Claim),
                HoldAnswer::Refused { .. }
            ));
            assert!(host.devices().await.is_empty());
        }
    }

    #[tokio::test]
    async fn missing_inventory_keeps_the_live_hold() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(Vec::new(), folder.path());
        assert_eq!(host.holds.ask("a", HoldRequest::Claim), HoldAnswer::Granted);
        let rows = host.devices().await;
        assert_eq!(rows[0].state, "unavailable");
        assert!(rows[0].session.is_some());
        assert_eq!(host.holds.ask("a", HoldRequest::Renew), HoldAnswer::Granted);
    }

    #[tokio::test]
    async fn a_device_that_cannot_be_cleaned_up_is_shown_as_unusable() {
        let folder = tempfile::tempdir().unwrap();
        let rows = host(Vec::new(), folder.path()).devices().await;
        assert_eq!(rows[0].state, "unavailable");
        assert_eq!(rows[0].unavailable_reason.as_deref(), Some(NOT_CLEAN));
    }

    #[tokio::test]
    async fn people_are_told_that_this_machine_serves_automation() {
        let folder = tempfile::tempdir().unwrap();
        let host = host(vec![descriptor(DeviceState::Booted)], folder.path());
        assert_eq!(
            host.start_pairing("someone", None).await.unwrap_err(),
            "This machine serves automation only, so nobody can pair a browser with it."
        );
        assert!(host.end_session("m", "d").await.is_err());
        // Nothing of a lease channel is offered, so a client that wants one is refused early.
        assert_eq!(host.lease().unwrap().features.len(), 0);
        assert!(!host.restarts_with_build());
    }

    #[tokio::test]
    async fn an_agent_works_inside_the_device_but_gets_no_shell() {
        use tether_hub_link::agent::{Reply, Request, guest};

        let folder = tempfile::tempdir().unwrap();
        let mut holds = hold::tests::parts();
        holds.guest = Arc::new(hold::tests::FakeGuest(true.into()));
        let host = host_with(vec![descriptor(DeviceState::Booted)], folder.path(), holds);
        let agent = host.agent("d".into(), FrameSize::negotiated(None)).unwrap();
        agent.claim().await.unwrap();
        let step = async |tool: &str, arguments: serde_json::Value| {
            let request = Request {
                tool: tool.into(),
                arguments: arguments.as_object().unwrap().clone(),
            };
            agent.call(request, Default::default()).await
        };

        let place = serde_json::json!({"latitude": 48.0, "longitude": 11.0});
        assert!(matches!(
            step("set_location", place).await,
            Reply::Done { .. }
        ));
        // It erases data, which nothing allows in advance, and nobody is here to say yes.
        let app = serde_json::json!({"bundle_id": "com.example.Notes"});
        let Reply::Failed { message } = step("uninstall_app", app).await else {
            panic!("the app is gone");
        };
        assert_eq!(message, guest::NOBODY_AT_A_WORKER);
        // The device goes with its hold, so nothing is written down to put back.
        assert!(!folder.path().join("leases-restore").exists());
        assert!(agent.lease_device().unwrap().commands().is_none());
    }

    #[test]
    fn each_loss_of_the_hub_is_told_once() {
        let mut told = Told::default();
        let mut next = |status| {
            told.next(status, "https://h")
                .map(|(event, text, _)| (event, text))
        };
        let lost = || LinkStatus::Disconnected {
            reason: "No route.".into(),
            retry_in: Duration::from_secs(2),
        };
        let joined = || LinkStatus::Connected {
            host_id: "1".into(),
            host_name: "linux-1".into(),
        };
        let refused = |reason: &str| LinkStatus::Rejected {
            reason: reason.into(),
            retry_in: Duration::from_secs(300),
        };
        assert_eq!(next(LinkStatus::Connecting).unwrap().0, "hub_connecting");
        assert_eq!(
            next(lost()).unwrap().1,
            "Cannot reach the fleet hub at https://h: No route. Trying again."
        );
        assert_eq!(next(LinkStatus::Connecting), None);
        assert_eq!(next(lost()), None);
        assert_eq!(
            next(joined()).unwrap().1,
            "Joined the fleet hub at https://h as linux-1."
        );
        assert!(next(lost()).unwrap().1.starts_with("Lost"));
        assert!(next(joined()).unwrap().1.contains("again, as linux-1"));
        assert_eq!(next(refused("Revoked.")).unwrap().0, "hub_refused");
        assert_eq!(next(refused("Revoked.")), None);
        assert_eq!(next(lost()), None);
        assert_eq!(next(LinkStatus::Stopped).unwrap().0, "hub_stopped");
    }
}
