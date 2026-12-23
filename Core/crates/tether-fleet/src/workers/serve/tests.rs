//! A worker's life around a made-up device, in a real pool. The hub's address leads nowhere, so
//! the tests take the place of its agents.
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use async_trait::async_trait;
use serde_json::Value;
use tether_android_host::LeaseRequest;
use tether_android_host::avd::GpuMode;
use tether_android_host::host::{Fill, Made};
use tether_android_host::sdk::SystemImage;
use tether_core::device::DeviceBackend;
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceKind, DevicePlatform, DeviceState, SimulatorDetails,
};
use tether_core::testing::FakeBackend;
use tether_device_agent::{AgentHost, HoldAnswer, HoldRequest};
use tether_fleet_client::worker::Baseline;
use tokio::sync::{Notify, mpsc};

use super::actions::{Host, Measured};
use super::life::{Machine, live};
use super::signals::{Stopper, Stops};
use super::*;
use crate::workers::marker;
use crate::workers::paths::POOL_DRAIN;
use crate::workers::plan::Readings;

const DEVICE: &str = "Fleet-CI-1";
/// Long enough for the busiest machine: a test that waits this long has failed.
const PATIENCE: Duration = Duration::from_secs(60);

struct FakeMachine {
    backend: Arc<FakeBackend>,
    runs: AtomicBool,
    crashed: AtomicBool,
    starts: AtomicUsize,
    retired: AtomicUsize,
    /// A start waits here until a test lets it go on.
    gate: Option<Notify>,
    cannot_make: bool,
    cannot_retire: bool,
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
            gate: None,
            cannot_make: false,
            cannot_retire: false,
        }
    }
}

impl hold::Guest for FakeMachine {
    fn runs(&self, _: &str) -> bool {
        self.runs.load(SeqCst)
    }

    fn is_off(&self, _: &str) -> bool {
        !self.runs.load(SeqCst)
    }
}

#[async_trait]
impl Machine for FakeMachine {
    fn check(&self, _: &LeaseRequest) -> Result<(), String> {
        Ok(())
    }

    async fn make(&self, _: &LeaseRequest, _: Option<Fill>) -> Result<Made, String> {
        if self.cannot_make {
            return Err("The image is damaged.".into());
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
        self.runs.store(true, SeqCst);
        Ok(Measured {
            capabilities: Capabilities::DISPLAY,
            gpu: GpuMode::Software,
            renderer: None,
        })
    }

    fn crashed(&self, _: &str) -> bool {
        self.crashed.load(SeqCst)
    }

    async fn retire(&self) -> Result<(), String> {
        self.retired.fetch_add(1, SeqCst);
        if self.cannot_retire {
            return Err("The emulator did not stop.".into());
        }
        Ok(())
    }

    fn backend(self: Arc<Self>) -> Arc<dyn DeviceBackend> {
        self.backend.clone()
    }

    fn versions(&self) -> Vec<String> {
        vec!["Android 15 (API 35)".into()]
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
        let folder = folder(marks);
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
            "pixel@1",
            // The machine that runs this test may be busy.
            "--load-limit",
            "off",
        ];
        args.extend(more);
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let options = Options::parse(&args).unwrap().unwrap();
        let machine = Arc::new(machine);
        let (output, lines) = events::tests::recorded();
        let (stopper, stops): (Stopper, Stops) = Stopper::new();
        let (sender, linked) = mpsc::unbounded_channel();
        let held = Arc::new(android_baseline(&options.pool, &options.baseline).unwrap());
        let life = tokio::spawn(live(Worker {
            options,
            token: "token".into(),
            held,
            machine: machine.clone(),
            output,
            stops,
            read: Arc::new(|| Readings {
                pressure: Some(1),
                memory_gb: Some(8.0),
                free_disk_gb: Some(100.0),
            }),
            headers: HeaderFile::none(),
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

    let (mut bench, life) = Bench::start(FakeMachine::default(), &[], &[]);
    let host = bench.host().await;
    let ask = |request| host.holds.access(DEVICE.into(), "a".into(), request);
    assert_eq!(ask(HoldRequest::Claim).await, HoldAnswer::Granted);
    bench.stopper.ask_for_release();
    store::ensure_dir(&bench.pool().join(POOL_DRAIN)).unwrap();
    // Longer than two looks at an unused device.
    tokio::time::sleep(Duration::from_secs(8)).await;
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
async fn a_device_nobody_takes_goes_after_its_time() {
    let (bench, life) = Bench::start(FakeMachine::default(), &[], &["--idle", "10s"]);
    ended(life).await.unwrap();
    assert_eq!(bench.events().last().unwrap(), "retired");
    assert!(!bench.events().contains(&"claimed".to_owned()));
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
    assert_eq!(bench.events(), ["pool_reserved"]);
    assert!(!bench.occupied());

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
    assert!(bench.occupied(), "recovery has to look at it");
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
