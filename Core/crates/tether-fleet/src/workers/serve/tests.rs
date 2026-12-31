//! A worker's life around a made-up device, in a real pool. The hub's address leads nowhere, so
//! the tests take the place of its agents.
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use async_trait::async_trait;
use serde_json::Value;
use tether_android_host::avd::GpuMode;
use tether_android_host::host::{Fill, Made};
use tether_android_host::sdk::SystemImage;
use tether_android_host::{Isolation, LeaseRequest};
use tether_core::device::DeviceBackend;
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceKind, DevicePlatform, DeviceState, SimulatorDetails,
    TouchPoint,
};
use tether_core::testing::FakeBackend;
use tether_device_agent::{AdbHost, AgentHost, DeviceScreens, HoldAnswer, HoldRequest};
use tether_fleet_client::worker::Baseline;
use tether_hub_link::connector::HostActions;
use tether_hub_link::device_filter::SCREEN_H264;
use tether_hub_link::lease::Feature;
use tether_hub_link::lease::adb::AdbDevice;
use tether_hub_link::lease::screen::{self, Code, Phase, Touch};
use tether_hub_link::watch::FrameSize;
use tokio::sync::{Notify, mpsc};

use super::actions::{Host, Measured};
use super::life::{Machine, live, noticed};
use super::signals::{Stopper, Stops};
use super::*;
use crate::workers::marker;
use crate::workers::paths::POOL_DRAIN;
use crate::workers::plan::Readings;
use crate::workers::slots::{Outcome, SlotRecord, State};

const DEVICE: &str = "Fleet-CI-1";
/// Long enough for the busiest machine: a test that waits this long has failed.
const PATIENCE: Duration = Duration::from_secs(60);

struct FakeMachine {
    backend: Arc<FakeBackend>,
    runs: AtomicBool,
    crashed: AtomicBool,
    starts: AtomicUsize,
    retired: AtomicUsize,
    /// The device was asked for without a network.
    offline: AtomicBool,
    /// The one private copy made when the baseline carries saved data.
    copy: Mutex<Option<tempfile::TempDir>>,
    /// A start or a failed creation waits here until a test lets it go on.
    gate: Option<Notify>,
    cannot_make: bool,
    cannot_retire: bool,
    /// The machine says that its memory is critically short.
    pressed: AtomicBool,
    /// Its device has an encoder for H.264.
    encodes: bool,
}

fn device() -> DeviceDescriptor {
    DeviceDescriptor {
        id: DEVICE.into(),
        name: "Pixel 9 (Android 15)".into(),
        kind: DeviceKind::Emulator,
        platform: DevicePlatform::Android,
        os_version: "15".into(),
        model_name: "Pixel 9".into(),
        model_identifier: None,
        state: DeviceState::Shutdown,
        backend_id: "android-host".into(),
        unavailability_reason: None,
        simulator: SimulatorDetails::default(),
    }
}

impl Default for FakeMachine {
    fn default() -> Self {
        Self {
            backend: Arc::new(FakeBackend::with_devices("android-host", vec![device()])),
            runs: AtomicBool::default(),
            crashed: AtomicBool::default(),
            starts: AtomicUsize::default(),
            retired: AtomicUsize::default(),
            offline: AtomicBool::default(),
            copy: Mutex::new(None),
            gate: None,
            cannot_make: false,
            cannot_retire: false,
            pressed: AtomicBool::default(),
            encodes: false,
        }
    }
}

impl hold::Guest for FakeMachine {
    fn runs(&self, _: &str) -> bool {
        self.runs.load(SeqCst)
    }

    fn is_off(&self, _: &str) -> bool {
        !self.runs.load(SeqCst) && !self.crashed.load(SeqCst)
    }

    fn crashed(&self, _: &str) -> bool {
        self.crashed.load(SeqCst)
    }
}

#[async_trait]
impl Machine for FakeMachine {
    fn check(&self, _: &LeaseRequest) -> Result<(), String> {
        Ok(())
    }

    async fn make(&self, request: &LeaseRequest, fill: Option<Fill>) -> Result<Made, String> {
        self.offline.store(request.block_network, SeqCst);
        if self.cannot_make {
            if let Some(gate) = &self.gate {
                gate.notified().await;
            }
            return Err("The image is damaged.".into());
        }
        if let Some(fill) = fill {
            let copy = tempfile::tempdir().unwrap();
            std::fs::set_permissions(copy.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            // The host restores into a new AVD under its private home. The system
            // temporary directory itself can be shared with other accounts.
            let avd = copy.path().join("fresh.avd");
            store::ensure_dir(&avd).unwrap();
            std::fs::write(avd.join("config.ini"), "fresh").unwrap();
            fill(&avd)?;
            *self.copy.lock().unwrap() = Some(copy);
        }
        Ok(Made {
            descriptor: device(),
            image: SystemImage {
                api: 35,
                platform: "android-35".into(),
                tag: "google_apis".into(),
                abi: "x86_64".into(),
                folder: "/opt/android".into(),
                tag_display: None,
            },
            gpu: GpuMode::Software,
        })
    }

    async fn start(&self, _: &str) -> Result<Measured, String> {
        self.starts.fetch_add(1, SeqCst);
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        self.backend.boot(DEVICE).await.unwrap();
        self.runs.store(true, SeqCst);
        Ok(Measured {
            capabilities: Capabilities::DISPLAY,
            gpu: GpuMode::Software,
            renderer: None,
        })
    }

    async fn retire(&self) -> Result<(), String> {
        self.retired.fetch_add(1, SeqCst);
        if self.cannot_retire {
            return Err("The emulator did not stop.".into());
        }
        drop(self.copy.lock().unwrap().take());
        Ok(())
    }

    fn is_empty(&self) -> bool {
        !self.cannot_retire
    }

    fn backend(self: Arc<Self>) -> Arc<dyn DeviceBackend> {
        self.backend.clone()
    }

    fn adb(self: Arc<Self>) -> Arc<dyn AdbHost> {
        self
    }

    fn versions(&self) -> Vec<String> {
        vec!["Android 15 (API 35)".into()]
    }

    fn screens(self: Arc<Self>) -> Option<(Arc<dyn DeviceScreens>, bool)> {
        Some((Arc::new(NoPictures), self.encodes))
    }
}

struct NoPictures;

#[async_trait]
impl DeviceScreens for NoPictures {
    async fn open(
        &self,
        _: String,
        _: screen::Options,
        _: Arc<screen::Pictures>,
    ) -> Result<Box<dyn screen::Feed>, screen::Code> {
        Err(screen::Code::ScreenLost)
    }

    async fn send_touches(&self, _: &str, _: &[TouchPoint]) -> Result<(), screen::Code> {
        Ok(())
    }
}

impl AdbHost for FakeMachine {
    fn emulator(&self, _: String) -> Arc<dyn AdbDevice> {
        unreachable!("no agent asks this machine for adb")
    }
}

struct Bench {
    folder: tempfile::TempDir,
    machine: Arc<FakeMachine>,
    lines: Arc<Mutex<Vec<Value>>>,
    stopper: Stopper,
    linked: mpsc::UnboundedReceiver<Arc<Host>>,
}

fn folder(marks: &[&str]) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["state", "pool", "pool/1"] {
        store::ensure_dir(&folder.path().join(name)).unwrap();
    }
    for mark in marks {
        store::ensure_dir(&folder.path().join("pool/1").join(mark)).unwrap();
    }
    Baseline::create(
        &folder.path().join("pool"),
        "pixel@1",
        Platform::Android,
        "phone@system-images/android-35/google_apis/x86_64/",
    )
    .unwrap();
    folder
}

impl Bench {
    /// Runs a worker's life in a task of its own.
    fn start(
        machine: FakeMachine,
        marks: &[&str],
        more: &[&str],
    ) -> (Self, tokio::task::JoinHandle<Result<(), String>>) {
        Self::start_from(machine, folder(marks), "pixel@1", more)
    }

    fn start_from(
        machine: FakeMachine,
        folder: tempfile::TempDir,
        baseline: &str,
        more: &[&str],
    ) -> (Self, tokio::task::JoinHandle<Result<(), String>>) {
        let at = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
        let (state, pool) = (at("state"), at("pool"));
        let mut args = vec![
            "--hub",
            "http://127.0.0.1:9",
            "--state-dir",
            &state,
            "--fleet-worker-pool",
            &pool,
            "--fleet-baseline",
            baseline,
            // The machine that runs this test may be busy.
            "--load-limit",
            "off",
        ];
        args.extend(more);
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let options = Options::parse(&args).unwrap().unwrap();
        let machine = Arc::new(machine);
        let readings = machine.clone();
        let (output, lines) = events::tests::recorded();
        let (stopper, stops): (Stopper, Stops) = Stopper::new();
        let (sender, linked) = mpsc::unbounded_channel();
        let Source::Android(selection) = &options.source else {
            panic!("expected an Android baseline")
        };
        let held = Arc::new(android_baseline(&options.pool, selection).unwrap());
        let life = tokio::spawn(live(Worker {
            options,
            token: "token".into(),
            provider: Provider::Android {
                held,
                machine: machine.clone(),
            },
            output,
            stops,
            read: Arc::new(move || Readings {
                pressure: Some(if readings.pressed.load(SeqCst) { 4 } else { 1 }),
                memory_gb: Some(8.0),
                free_disk_gb: Some(100.0),
                free_percent: Some(50),
            }),
            headers: HeaderFile::none(),
            updates: None,
            linked: Some(sender),
        }));
        let bench = Self {
            folder,
            machine,
            lines,
            stopper,
            linked,
        };
        (bench, life)
    }

    async fn host(&mut self) -> Arc<Host> {
        tokio::time::timeout(PATIENCE, self.linked.recv())
            .await
            .expect("the worker offers its device")
            .expect("the worker still runs")
    }

    /// The events so far, without what the hub's link says.
    fn events(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .map(|line| line["event"].as_str().unwrap().to_owned())
            .filter(|event| !event.starts_with("hub_"))
            .collect()
    }

    async fn until(&self, event: &str) {
        let deadline = std::time::Instant::now() + PATIENCE;
        while !self.events().iter().any(|one| one == event) {
            assert!(std::time::Instant::now() < deadline, "no {event}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn occupied(&self) -> bool {
        self.pool().join("1").join(marker::OCCUPIED).exists()
    }

    fn pool(&self) -> PathBuf {
        self.folder.path().join("pool")
    }
}

async fn ended(life: tokio::task::JoinHandle<Result<(), String>>) -> Result<(), String> {
    tokio::time::timeout(PATIENCE, life)
        .await
        .expect("the worker ends")
        .expect("the worker does not panic")
}

fn is_refused(answer: HoldAnswer) -> bool {
    matches!(answer, HoldAnswer::Refused { .. })
}

#[tokio::test]
async fn a_device_serves_one_lease_and_then_its_place_is_free() {
    let (mut bench, life) = Bench::start(FakeMachine::default(), &[], &[]);
    let host = bench.host().await;
    assert!(bench.occupied());
    assert_eq!(
        bench.machine.starts.load(SeqCst),
        0,
        "it starts for its agent"
    );
    let ask = |owner: &str, request| host.holds.access(DEVICE.into(), owner.into(), request);
    assert_eq!(ask("a", HoldRequest::Claim).await, HoldAnswer::Granted);
    assert!(is_refused(ask("b", HoldRequest::Claim).await));
    bench.until("claimed").await;
    host.holds.release(DEVICE.into(), "a".into()).await;
    assert!(is_refused(ask("b", HoldRequest::Claim).await));
    ended(life).await.unwrap();
    assert_eq!(
        bench.events(),
        [
            "pool_reserved",
            "provisioned",
            "started",
            "claimed",
            "retiring",
            "retired"
        ]
    );
    assert_eq!(bench.machine.retired.load(SeqCst), 1);
    assert!(!bench.occupied());
    // The supervisor matches these with its own records.
    let lines = bench.lines.lock().unwrap();
    let retired = lines
        .iter()
        .find(|line| line["event"] == "retired")
        .unwrap();
    assert_eq!(retired["device"], DEVICE);
    assert_eq!(retired["pool_slot"], "1");
    assert_eq!(retired["worker_generation"], lines[0]["worker_generation"]);
}

#[tokio::test]
async fn adb_is_offered_only_when_the_worker_was_told_to() {
    for (more, offered) in [
        (&[][..], &[][..]),
        (&["--fleet-agent-adb"], &[Feature::Adb]),
        (
            &["--fleet-agent-adb", "--fleet-agent-screen"],
            &[Feature::Screen, Feature::Adb],
        ),
    ] {
        let (mut bench, life) = Bench::start(FakeMachine::default(), &[], more);
        let host = bench.host().await;
        assert_eq!(host.lease().unwrap().features, offered);
        // What the hub asks of a device before it offers adb on it.
        assert!(host.agents_only() && host.single_use());
        // A shell can take away rules inside Android, so with adb they are never all there is.
        let offline = bench.machine.offline.load(SeqCst);
        if more.is_empty() {
            assert!(!offline);
        } else {
            assert_eq!(Isolation::of(offline), Isolation::Machine);
        }
        bench.stopper.stop();
        ended(life).await.unwrap();
    }
}

#[tokio::test]
async fn the_live_screen_is_offered_only_when_the_operator_turned_it_on() {
    for (switched, encodes) in [(false, true), (true, false), (true, true)] {
        let machine = FakeMachine {
            encodes,
            ..FakeMachine::default()
        };
        let more: &[&str] = if switched {
            &["--fleet-agent-screen"]
        } else {
            &[]
        };
        let (mut bench, life) = Bench::start(machine, &[], more);
        let host = bench.host().await;
        let features = host.lease().unwrap().features;
        assert_eq!(features.contains(&Feature::Screen), switched);
        assert_eq!(features.len(), usize::from(switched));
        let row = host.devices().await.remove(0);
        let says = row.capabilities.contains(SCREEN_H264);
        assert_eq!(says, switched && encodes, "{switched} {encodes}");
        let agent = host
            .agent(DEVICE.into(), FrameSize::negotiated(None))
            .unwrap();
        agent.claim().await.unwrap();
        let shown = agent
            .lease_device()
            .is_some_and(|held| held.screen().is_some());
        assert_eq!(shown, switched);
        agent.release().await;
        ended(life).await.unwrap();
    }
}

#[tokio::test]
async fn only_the_holder_touches_the_live_screen() {
    let (mut bench, life) = Bench::start(
        FakeMachine::default(),
        &[],
        &[
            "--fleet-agent-screen",
            "--fleet-worker-warm",
            "--fleet-worker-idle",
            "1h",
        ],
    );
    let host = bench.host().await;
    let agent = host
        .agent(DEVICE.into(), FrameSize::negotiated(None))
        .unwrap();
    agent.claim().await.unwrap();
    let screen = agent.lease_device().unwrap().screen().unwrap();
    let finger = |finger, phase| Touch {
        finger,
        phase,
        x: 0.5,
        y: 0.5,
    };
    let down = screen.touch(&[finger(0, Phase::Begin)]).await;
    assert_eq!((down.result, down.down), (Ok(()), true));
    let up = screen.touch(&[finger(0, Phase::End)]).await;
    assert_eq!((up.result, up.down), (Ok(()), false));

    agent.release().await;
    let late = screen.touch(&[finger(0, Phase::Begin)]).await;
    assert_eq!((late.result, late.down), (Err(Code::HoldEnded), false));
    ended(life).await.unwrap();
}

#[tokio::test]
async fn a_supervisor_or_a_drain_takes_only_a_device_nobody_has() {
    let (mut bench, life) = Bench::start(
        FakeMachine::default(),
        &[],
        &["--fleet-worker-warm", "--fleet-worker-idle", "1h"],
    );
    bench.host().await;
    assert_eq!(bench.machine.starts.load(SeqCst), 1);
    bench.stopper.ask_for_release();
    ended(life).await.unwrap();
    assert_eq!(
        bench.events(),
        [
            "pool_reserved",
            "provisioned",
            "warmed",
            "started",
            "waiting",
            "worker_released",
            "retiring",
            "retired"
        ]
    );
    let rule = bench.lines.lock().unwrap().last().unwrap()["rule"].clone();
    assert_eq!(rule, "released");

    let (mut bench, life) = Bench::start(FakeMachine::default(), &[], &[]);
    let host = bench.host().await;
    let ask = |request| host.holds.access(DEVICE.into(), "a".into(), request);
    assert_eq!(ask(HoldRequest::Claim).await, HoldAnswer::Granted);
    bench.stopper.ask_for_release();
    store::ensure_dir(&bench.pool().join(POOL_DRAIN)).unwrap();
    // Longer than two looks at an unused device. The clock is paused for this wait alone, so that
    // it cannot run ahead of the other time limits here.
    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(8)).await;
    tokio::time::resume();
    assert_eq!(ask(HoldRequest::Renew).await, HoldAnswer::Granted);
    assert!(!life.is_finished());
    // A worker that has to stop ends the hold as well.
    bench.stopper.stop();
    ended(life).await.unwrap();
    assert!(is_refused(ask(HoldRequest::Renew).await));
    assert!(!bench.occupied());
}

#[tokio::test]
async fn a_drain_ends_an_unused_device() {
    let (mut bench, life) = Bench::start(FakeMachine::default(), &[], &[]);
    bench.host().await;
    store::ensure_dir(&bench.pool().join(POOL_DRAIN)).unwrap();
    ended(life).await.unwrap();
    assert!(bench.events().contains(&"worker_drained".to_owned()));
    assert!(!bench.occupied());
}

#[tokio::test]
async fn a_device_waits_for_memory_before_it_starts_ahead() {
    let short = || FakeMachine {
        pressed: AtomicBool::new(true),
        ..FakeMachine::default()
    };
    let warm = ["--fleet-worker-warm", "--fleet-worker-idle", "1h"];
    let (mut bench, life) = Bench::start(short(), &[], &warm);
    bench.until("warm_waiting").await;
    assert!(!bench.occupied(), "nothing is reserved while it waits");
    bench.machine.pressed.store(false, SeqCst);
    bench.host().await;
    assert_eq!(bench.machine.starts.load(SeqCst), 1);
    // Short again: what nobody took is given back.
    bench.machine.pressed.store(true, SeqCst);
    ended(life).await.unwrap();
    let events = bench.events();
    assert!(events.contains(&"worker_pressure".to_owned()));
    let waits = events.iter().filter(|event| *event == "warm_waiting");
    assert_eq!(waits.count(), 1);

    let (bench, life) = Bench::start(short(), &[], &warm);
    bench.until("warm_waiting").await;
    bench.stopper.stop();
    ended(life).await.unwrap();
    assert_eq!(bench.machine.starts.load(SeqCst), 0);
    assert!(!bench.occupied());
}

#[tokio::test]
async fn an_unused_started_device_that_ends_by_itself_is_retired() {
    let (mut bench, life) = Bench::start(
        FakeMachine::default(),
        &[],
        &["--fleet-worker-warm", "--fleet-worker-idle", "1h"],
    );
    let host = bench.host().await;
    bench.machine.runs.store(false, SeqCst);
    bench.machine.crashed.store(true, SeqCst);
    // Nobody gets it in the meantime either.
    let claim = host
        .holds
        .access(DEVICE.into(), "a".into(), HoldRequest::Claim);
    assert!(is_refused(claim.await));
    ended(life).await.unwrap();
    assert!(bench.events().contains(&"worker_crashed".to_owned()));
    assert!(!bench.occupied());
}

#[tokio::test]
async fn restarting_from_a_saved_android_disk_keeps_neither_running_state_nor_last_holders_edits() {
    use std::fs;
    use tether_fleet_client::worker::image;

    let mut root = folder(&[]);
    let pool = root.path().join("pool");
    let source = root.path().join("saved.avd");
    fs::create_dir_all(source.join("snapshots/default")).unwrap();
    fs::write(source.join("config.ini"), "old configuration").unwrap();
    fs::write(source.join("snapshots/default/ram.bin"), "old session").unwrap();
    fs::write(source.join("userdata-qemu.img"), "prepared disk").unwrap();
    let saved = image::seal(
        &pool,
        "pixel@2",
        &Baseline::load(&pool, "pixel@1").unwrap(),
        &source,
        image::Facts {
            source: "Fleet-CI-00000000-0000-4000-8000-00000000A00E".into(),
            build: "7".into(),
            tier: None,
            quiet: true,
            tether: "0.0.0".into(),
        },
    )
    .unwrap();
    let mut previous = None;
    for _ in 0..2 {
        let (mut bench, life) = Bench::start_from(
            FakeMachine::default(),
            root,
            &saved.pin(),
            &[
                "--fleet-worker-warm",
                "--fleet-worker-idle",
                "1h",
                "--fleet-agent-adb",
            ],
        );
        let host = bench.host().await;
        let generation = bench.lines.lock().unwrap()[0]["worker_generation"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(previous.as_deref(), Some(generation.as_str()));
        previous = Some(generation);
        assert!(
            bench
                .events()
                .iter()
                .any(|event| event == "baseline_copied")
        );
        assert_eq!(bench.machine.starts.load(SeqCst), 1);
        assert_eq!(
            Isolation::of(bench.machine.offline.load(SeqCst)),
            Isolation::Machine
        );
        let copy = bench
            .machine
            .copy
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .path()
            .join("fresh.avd");
        assert_eq!(
            fs::read_to_string(copy.join("config.ini")).unwrap(),
            "fresh"
        );
        assert!(!copy.join("snapshots").exists());
        let disk = copy.join("userdata-qemu.img");
        assert_eq!(fs::read_to_string(&disk).unwrap(), "prepared disk");
        assert_eq!(
            host.holds
                .access(DEVICE.into(), "a".into(), HoldRequest::Claim)
                .await,
            HoldAnswer::Granted
        );
        fs::write(&disk, "holder's edits").unwrap();
        host.holds.release(DEVICE.into(), "a".into()).await;
        ended(life).await.unwrap();
        assert!(!copy.exists() && !bench.occupied());
        root = bench.folder;
    }
}

#[tokio::test]
async fn a_held_android_process_that_exits_cannot_rejoin_its_generation() {
    let warm = ["--fleet-worker-warm", "--fleet-worker-idle", "1h"];
    for warmup in [warm.as_slice(), &[]] {
        let (mut bench, life) = Bench::start(FakeMachine::default(), &[], warmup);
        let host = bench.host().await;
        let ask = |request| host.holds.access(DEVICE.into(), "a".into(), request);
        assert_eq!(ask(HoldRequest::Claim).await, HoldAnswer::Granted);
        bench.until("claimed").await;
        if warmup.is_empty() {
            assert_eq!(ask(HoldRequest::VerifyShutdown).await, HoldAnswer::Granted);
            bench.machine.start(DEVICE).await.unwrap();
        }

        // A missing observation alone refuses a step but leaves a healthy owner in control.
        bench.machine.runs.store(false, SeqCst);
        assert!(is_refused(ask(HoldRequest::VerifyBooted).await));
        assert_eq!(ask(HoldRequest::Renew).await, HoldAnswer::Granted);
        bench.machine.runs.store(true, SeqCst);
        assert_eq!(ask(HoldRequest::VerifyBooted).await, HoldAnswer::Granted);

        // Unlike an inventory gap, the owned process has now exited. The next call or the
        // worker clock must end this hold even if a matching guest later appears.
        bench.machine.runs.store(false, SeqCst);
        bench.machine.crashed.store(true, SeqCst);
        if warmup.is_empty() {
            host.holds.tick(std::time::Instant::now());
        }
        assert!(
            is_refused(ask(HoldRequest::Renew).await),
            "renewed after process exit"
        );
        assert!(is_refused(ask(HoldRequest::VerifyShutdown).await));
        assert!(is_refused(ask(HoldRequest::BeginFlowStart).await));
        bench.machine.crashed.store(false, SeqCst);
        bench.machine.runs.store(true, SeqCst);
        assert!(is_refused(ask(HoldRequest::VerifyBooted).await));
        assert!(is_refused(ask(HoldRequest::Claim).await));
        ended(life).await.unwrap();
        assert_eq!(bench.machine.starts.load(SeqCst), 1);
        assert_eq!(bench.machine.retired.load(SeqCst), 1);
        assert_eq!(
            bench
                .events()
                .iter()
                .filter(|event| *event == "worker_crashed")
                .count(),
            1
        );
        assert!(!bench.occupied());
    }
}

#[tokio::test]
async fn a_stop_during_the_start_deletes_the_device() {
    let machine = FakeMachine {
        gate: Some(Notify::new()),
        ..FakeMachine::default()
    };
    let (mut bench, life) = Bench::start(
        machine,
        &[],
        &["--fleet-worker-warm", "--fleet-worker-idle", "1h"],
    );
    bench.until("provisioned").await;
    bench.stopper.stop();
    ended(life).await.unwrap();
    assert!(bench.linked.try_recv().is_err(), "no hub heard of it");
    assert_eq!(
        bench.events(),
        ["pool_reserved", "provisioned", "retiring", "retired"]
    );
    assert!(!bench.occupied());
}

#[tokio::test]
async fn work_that_takes_too_long_is_told_once_and_goes_on() {
    let told = AtomicUsize::default();
    let slow = || {
        told.fetch_add(1, SeqCst);
    };
    assert_eq!(noticed(async { 1 }, PATIENCE, slow).await, 1);
    assert_eq!(told.load(SeqCst), 0);

    let gate = Notify::new();
    let work = async {
        gate.notified().await;
        2
    };
    let open = || {
        told.fetch_add(1, SeqCst);
        gate.notify_one();
    };
    // Only what `slow` does lets the work end.
    let done = noticed(work, Duration::from_millis(10), open);
    assert_eq!(tokio::time::timeout(PATIENCE, done).await.unwrap(), 2);
    assert_eq!(told.load(SeqCst), 1);
}

#[tokio::test]
async fn a_place_is_given_back_only_when_its_device_is_gone() {
    let (bench, life) = Bench::start(
        FakeMachine {
            cannot_make: true,
            ..FakeMachine::default()
        },
        &[],
        &[],
    );
    assert_eq!(ended(life).await.unwrap_err(), "The image is damaged.");
    assert_eq!(bench.events(), ["pool_reserved", "slot_closed"]);
    assert!(!bench.occupied());
    {
        let lines = bench.lines.lock().unwrap();
        assert_eq!(lines[1]["worker_generation"], lines[0]["worker_generation"]);
        assert_eq!(lines[1]["pool_slot"], "1");
        assert!(lines[1].get("device").is_none());
        let mut slot = SlotRecord::default();
        for line in lines.iter() {
            slot.apply(line.to_string().as_bytes(), 1);
        }
        // The supervisor cools the target on failure, even when a restarted
        // supervisor only followed the worker and cannot see its exit status.
        let saved = serde_json::to_vec(&slot).unwrap();
        for exit in [Some(1), None] {
            let mut slot: SlotRecord = serde_json::from_slice(&saved).unwrap();
            assert_eq!(
                slot.finish(exit, false, false, 2),
                Outcome::Freed {
                    used: false,
                    failed: true,
                    crashed: false,
                    idle: false
                }
            );
            assert_eq!(slot.state, State::Free);
            assert_eq!(slot.reason.as_deref(), Some("worker_failed"));
        }
    }

    let (bench, life) = Bench::start(
        FakeMachine {
            cannot_retire: true,
            ..FakeMachine::default()
        },
        &[],
        &["--idle", "10s"],
    );
    assert_eq!(ended(life).await.unwrap_err(), "The emulator did not stop.");
    assert_eq!(bench.events().last().unwrap(), "cleanup_unconfirmed");
    assert!(!bench.events().contains(&"claimed".to_owned()));
    assert!(bench.occupied(), "recovery has to look at it");
}

#[tokio::test]
async fn a_failed_creation_that_cannot_release_its_place_stays_parked() {
    let (bench, life) = Bench::start(
        FakeMachine {
            cannot_make: true,
            gate: Some(Notify::new()),
            ..FakeMachine::default()
        },
        &[],
        &[],
    );
    bench.until("pool_reserved").await;
    let occupied = bench.pool().join("1").join(marker::OCCUPIED);
    std::fs::write(occupied.join("left"), b"keep").unwrap();
    bench.machine.gate.as_ref().unwrap().notify_one();
    assert_eq!(ended(life).await.unwrap_err(), "The image is damaged.");
    assert_eq!(bench.events(), ["pool_reserved", "cleanup_unconfirmed"]);
    assert!(bench.occupied());
    let mut slot = SlotRecord::default();
    for line in bench.lines.lock().unwrap().iter() {
        slot.apply(line.to_string().as_bytes(), 1);
    }
    assert_eq!(
        slot.finish(Some(1), true, false, 2),
        Outcome::Parked("cleanup_unconfirmed")
    );
}

#[tokio::test]
async fn a_simulator_never_lands_here() {
    // Neither in the place of the pool ...
    let (bench, life) = Bench::start(FakeMachine::default(), &[marker::IOS_ONLY], &[]);
    let error = ended(life).await.unwrap_err();
    assert!(error.starts_with("No free Fleet worker slot."), "{error}");
    assert!(bench.events().is_empty());
    // ... nor as a baseline.
    let folder = folder(&[]);
    let pool = folder.path().join("pool");
    Baseline::create(
        &pool,
        "iphone@1",
        Platform::Ios,
        "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3",
    )
    .unwrap();
    let error = android_baseline(&pool, "iphone@1").err().unwrap();
    assert!(error.contains("need a Mac"), "{error}");
    android_baseline(&pool, "pixel@1").unwrap();
}

#[test]
fn a_worker_has_its_folder_to_itself() {
    let folder = folder(&[]);
    let state = folder.path().join("state");
    let lock = take_state(&state).unwrap();
    let second = take_state(&state).err().unwrap();
    assert!(second.contains("separate directory"), "{second}");
    drop(lock);
    // What a Mac's worker left is not for this one to judge.
    std::fs::create_dir(state.join(EMULATORS)).unwrap();
    let foreign = take_state(&state).err().unwrap();
    assert!(foreign.contains(EMULATORS), "{foreign}");
}

#[test]
fn a_folder_that_is_open_to_others_is_refused_with_one_typed_line() {
    let folder = folder(&[]);
    let state = folder.path().join("state");
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let output = Output::with_sink(
        true,
        Box::new(move |event, line| {
            sink.lock()
                .unwrap()
                .push((event.to_owned(), line.to_owned()))
        }),
    );
    // A folder that is not there, or is as it should be, is no refusal.
    output.refused_root(&folder.path().join("missing"));
    drop(take_state(&state).unwrap());
    output.refused_root(&state);
    assert!(lines.lock().unwrap().is_empty());

    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(take_state(&state).is_err());
    output.refused_root(&state);
    let lines = lines.lock().unwrap();
    let [(event, line)] = lines.as_slice() else {
        panic!("{lines:?}");
    };
    assert_eq!(event, "root_rejected");
    let place = folder.path().to_string_lossy();
    assert!(!line.contains(place.as_ref()), "{line}");
}

#[test]
fn a_device_folder_that_is_open_to_others_is_refused_with_one_typed_line() {
    let folder = folder(&[]);
    let state = folder.path().join("state");
    let _lock = take_state(&state).unwrap();
    std::fs::create_dir(state.join(WORLD)).unwrap();
    std::fs::set_permissions(state.join(WORLD), std::fs::Permissions::from_mode(0o755)).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let output = Output::with_sink(
        true,
        Box::new(move |event, _| sink.lock().unwrap().push(event.to_owned())),
    );
    cannot_open(&HostError::Busy, &output);
    assert!(events.lock().unwrap().is_empty());
    let error = tether_android_host::World::open(&state.join(WORLD))
        .err()
        .unwrap();
    cannot_open(&error, &output);
    assert_eq!(*events.lock().unwrap(), ["sandbox_rejected"]);
}

#[test]
fn a_container_keeps_the_name_of_its_image_and_gets_the_memory_it_needs() {
    let folder = folder(&[]);
    let pool = folder.path().join("pool");
    let image = format!("container/team/android@sha256:{}", "0".repeat(64));
    let spec = format!("phone@{image}");
    Baseline::create(&pool, "box@1", Platform::Android, &spec).unwrap();
    let asked = |id: &str| life::request(&android_baseline(&pool, id).unwrap(), false);
    let container = asked("box@1");
    assert_eq!(container.image.as_deref(), Some(image.as_str()));
    assert_eq!(
        tether_android_host::container::image_of(container.image.as_deref()),
        android_baseline(&pool, "box@1")
            .unwrap()
            .baseline
            .container()
    );
    assert_eq!(container.memory_mb, 3072);
    let emulator = asked("pixel@1");
    assert_eq!(
        emulator.image.as_deref(),
        Some("system-images;android-35;google_apis;x86_64")
    );
    assert_eq!(emulator.memory_mb, 2048);
}

#[tokio::test]
async fn a_folder_that_cannot_be_deleted_at_once_is_deleted_a_moment_later() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join(WORLD);
    let logs = folder.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("emulator.log"), "").unwrap();
    // Closed for a moment, in place of a helper that goes on writing there.
    let mode = |mode| std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    let opened = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Root deletes it at the first attempt.
        let _ = mode(0o700);
    };
    let (removed, ()) = tokio::join!(remove_used_folder(&folder, HELPERS_END), opened);
    removed.unwrap();
    assert!(!folder.exists());
    remove_used_folder(&folder, Duration::ZERO).await.unwrap();
}
