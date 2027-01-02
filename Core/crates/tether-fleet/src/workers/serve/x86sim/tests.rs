use std::fs;
use std::time::Duration;

use super::*;
use tether_core::device::with_cancellation;
use tether_core::model::{AppLaunchOptions, Point};
use tokio_util::sync::CancellationToken;

fn setup() -> (tempfile::TempDir, Arc<Simulator>) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().canonicalize().unwrap().join("state");
    store::ensure_dir(&state).unwrap();
    let program = root.path().join("launcher");
    fs::write(
        &program,
        include_str!("../../../../tests/fixtures/simulator.py"),
    )
    .unwrap();
    // Use the fixture's interpreter directly. On Linux a concurrent fork can
    // keep the script open for writing and prevent executing the script itself.
    let mut config = Config::new("/usr/bin/env".into(), "iPhone 17 Pro", Some("27.2")).unwrap();
    config.fixture = Some(program);
    let sim = Simulator::new(config, &state).unwrap();
    (root, Arc::new(sim))
}

#[tokio::test]
async fn input_belongs_to_one_generation_and_stops_on_release() {
    let (root, sim) = setup();
    sim.create().await.unwrap();
    let row = sim.start().await.unwrap();
    assert_eq!(row.kind, "simulator");
    assert_eq!(row.platform, "iOS");
    assert_eq!(row.os_version.as_deref(), Some("27.2"));
    assert_eq!(row.traits.retention.as_deref(), Some(RETENTION_DISCARDED));
    assert_eq!(row.tags, ["x86sim"]);
    assert!(row.worker_image.is_none());
    let backend = Backend(sim.clone());
    assert!(backend.open_session("other").await.is_err());
    let session = backend.open_session(&row.id).await.unwrap();
    let point = Point::new(40., 100.);
    let log = || fs::read_to_string(root.path().join("events")).unwrap();
    let before = log();
    assert!(session.tap(Point::new(100., 50.)).await.is_err());
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        with_cancellation(cancelled, session.tap(point)).await,
        Err(DeviceError::Cancelled)
    );
    assert_eq!(log(), before);
    // Typed as two keys and a word, so the launcher never sees text that looks like its own flag.
    session.type_text("--phone").await.unwrap();
    assert_eq!(log().matches(r#""key", "0x2d""#).count(), 2);
    assert!(log().contains(r#""type", "phone""#));
    fs::write(root.path().join("fault"), "wrong").unwrap();
    assert!(session.tap(point).await.is_err());
    assert!(!log().contains("\"tap\""));
    fs::write(root.path().join("fault"), "rotated").unwrap();
    assert!(session.tap(point).await.is_err());
    assert!(!log().contains("\"tap\""));
    fs::remove_file(root.path().join("fault")).unwrap();
    session
        .swipe(point, Point::new(70., 90.), Duration::from_millis(250))
        .await
        .unwrap();
    let guard = sim.session.hold().await;
    let pending = tokio::spawn(async move { session.tap(point).await });
    tokio::task::yield_now().await;
    sim.end_access();
    drop(guard);
    assert_eq!(pending.await.unwrap(), Err(DeviceError::Cancelled));
    assert!(!log().contains("\"tap\""));
    assert!(backend.open_session(&row.id).await.is_err());
    sim.retire().await.unwrap();
    sim.retire().await.unwrap();
    assert_eq!(log().matches("\"delete\"").count(), 1);
}

#[tokio::test]
async fn app_operations_stay_on_the_selected_simulator() {
    let (root, sim) = setup();
    sim.create().await.unwrap();
    sim.start().await.unwrap();
    let session = Session(sim.clone());
    let bundle = "com.example.notes";
    let app = root.path().join("Notes.app");
    fs::create_dir(&app).unwrap();
    assert!(session.installed_apps().await.unwrap().is_empty());
    session.install_app(&app).await.unwrap();
    let apps = session.installed_apps().await.unwrap();
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].bundle_id, bundle);
    assert!(apps[0].is_developer_app && apps[0].is_removable);
    let mut options = AppLaunchOptions {
        terminate_running: true,
        ..Default::default()
    };
    assert!(session.launch_app("--phone", &options).await.is_err());
    session.launch_app(bundle, &options).await.unwrap();
    assert_eq!(
        session.foreground_app().await.unwrap().unwrap().name,
        "Demo"
    );
    session.terminate_app(bundle).await.unwrap();
    options.arguments.push("custom".into());
    assert!(session.launch_app(bundle, &options).await.is_err());
    assert!(session.foreground_app().await.unwrap().is_none());
    session.uninstall_app(bundle).await.unwrap();
    assert!(session.installed_apps().await.unwrap().is_empty());
    sim.retire().await.unwrap();
}

async fn wait_for_launcher(root: &Path) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.join("pending").exists() {
            // real-time: wait for the separate launcher process to reach its blocking call.
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("command reached the launcher");
}

#[tokio::test]
async fn an_expired_hold_cancels_an_in_flight_command_before_retirement() {
    let (root, sim) = setup();
    sim.create().await.unwrap();
    sim.start().await.unwrap();
    fs::write(root.path().join("fault"), "stall-tap").unwrap();
    let session = Session(sim.clone());
    let tap = tokio::spawn(async move { session.tap(Point::new(40., 100.)).await });
    wait_for_launcher(root.path()).await;
    sim.end_access();
    let result = tokio::time::timeout(Duration::from_secs(2), tap)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result, Err(DeviceError::Cancelled));
    sim.retire().await.unwrap();
    let log = fs::read_to_string(root.path().join("events")).unwrap();
    assert_eq!(log.matches("\"tap\"").count(), 1);
    assert_eq!(log.matches("\"delete\"").count(), 1);
}

#[tokio::test]
async fn a_stopped_phone_is_reported_lost_even_if_its_folder_remains() {
    let (_root, sim) = setup();
    sim.create().await.unwrap();
    sim.start().await.unwrap();
    fs::remove_file(sim.owned_path().unwrap().join("running")).unwrap();
    tokio::time::timeout(Duration::from_secs(5), sim.wait_for_loss(Duration::ZERO))
        .await
        .expect("worker detects the stopped phone");
    sim.retire().await.unwrap();
    assert!(!sim.state.join(RECORD).exists());
}

#[tokio::test]
async fn a_replaced_device_directory_never_receives_input_or_cleanup() {
    let (root, sim) = setup();
    sim.create().await.unwrap();
    sim.start().await.unwrap();
    let path = sim.owned_path().unwrap();
    fs::rename(path, root.path().join("original")).unwrap();
    fs::create_dir(path).unwrap();
    fs::write(path.join("name"), &sim.name).unwrap();
    let session = Session(sim.clone());
    assert!(session.tap(Point::new(40., 100.)).await.is_err());
    assert!(sim.retire().await.is_err());
    let log = fs::read_to_string(root.path().join("events")).unwrap();
    assert!(!log.contains("\"tap\"") && !log.contains("\"delete\""));
    assert!(path.exists() && sim.state.join(RECORD).exists());
}

#[tokio::test]
async fn duplicate_inventory_is_never_resolved_by_choosing_the_first() {
    let (root, sim) = setup();
    fs::write(root.path().join("fault"), "duplicate").unwrap();
    assert!(sim.create().await.unwrap_err().contains("identity"));
    assert!(sim.retire().await.is_err());
    let log = fs::read_to_string(root.path().join("events")).unwrap();
    assert!(!log.contains("\"start\"") && !log.contains("\"delete\""));
}

#[tokio::test]
async fn the_launcher_fixture_can_still_be_open_for_writing_during_provisioning() {
    let (root, sim) = setup();
    let _writer = fs::OpenOptions::new()
        .write(true)
        .open(root.path().join("launcher"))
        .unwrap();
    sim.create().await.unwrap();
    sim.retire().await.unwrap();
    assert!(!sim.state.join(RECORD).exists());
}

#[tokio::test]
async fn ambiguous_create_failures_keep_the_record_without_deleting() {
    for fault in [
        "create-error",
        "reject-copy",
        "reject-code",
        "reject-extra",
        "reject-signal",
        "reject-schema",
        "reject-unreadable",
        "reject-path",
        "reject-output",
        "reject-mismatch",
        "reject",
    ] {
        let (root, sim) = setup();
        fs::write(root.path().join("fault"), fault).unwrap();
        let error = sim.create().await.unwrap_err();
        assert!(error.contains("create failed"), "{fault}: {error}");
        let record = sim.state.join(RECORD);
        assert_eq!(fs::read_to_string(&record).unwrap(), sim.name, "{fault}");
        if fault == "reject" {
            assert!(sim.create_rejected.load(Ordering::Acquire));
            store::write_private(&record, b"Other").unwrap();
        }
        let before = fs::read(&record).unwrap();
        assert!(sim.retire().await.is_err(), "{fault}");
        assert_eq!(fs::read(record).unwrap(), before);
        let log = fs::read_to_string(root.path().join("events")).unwrap();
        assert!(!log.contains("\"delete\""));
    }
}

#[tokio::test]
async fn rejected_model_or_runtime_releases_only_an_absent_device() {
    for fault in ["reject-model", "reject-os", "reject-build", "reject"] {
        let (root, sim) = setup();
        let other = root.path().join("device-a64-unrelated");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("name"), "Other").unwrap();
        fs::write(root.path().join("fault"), fault).unwrap();
        let error = sim.create().await.unwrap_err();
        assert!(error.contains("create failed"), "{error}");
        assert!(!error.contains("iPhone"), "{error}");
        sim.retire().await.unwrap();
        assert!(!sim.state.join(RECORD).exists());
        assert_eq!(fs::read_to_string(other.join("name")).unwrap(), "Other");
        let log = fs::read_to_string(root.path().join("events")).unwrap();
        assert_eq!(log.matches("\"list\"").count(), 2);
        assert!(!log.contains("\"delete\""));
    }
}

#[tokio::test]
async fn a_create_timeout_keeps_the_record_even_after_a_refusal_message() {
    let (root, sim) = setup();
    fs::write(root.path().join("fault"), "reject-stall").unwrap();
    let worker = sim.clone();
    let task = tokio::spawn(async move { worker.provision().await });
    wait_for_launcher(root.path()).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(181)).await;
    let result = task.await.unwrap();
    tokio::time::resume();
    assert!(matches!(result, Err(DeviceError::TimedOut(_))));
    assert!(sim.retire().await.is_err());
    assert_eq!(
        fs::read_to_string(sim.state.join(RECORD)).unwrap(),
        sim.name
    );
    let log = fs::read_to_string(root.path().join("events")).unwrap();
    assert!(!log.contains("\"delete\""));
}
