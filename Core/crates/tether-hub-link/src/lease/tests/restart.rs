//! What a Tether that starts again knows about the holds of one that ended without cleaning up,
//! and how long a device stays out when nothing says that its last operation is over.

use std::os::unix::fs::PermissionsExt;

use super::super::markers::{HoldMarkers, digest};
use super::super::server::End;
use super::*;

const HOLD: &str = "0123456789abcdef0123456789abcdef";

/// The files of a crashed run's hold on `device`, in a folder that can or cannot be emptied.
fn crashed_hold(
    folder: &Path,
    device: &str,
    stuck: bool,
) -> (std::path::PathBuf, Arc<HoldMarkers>) {
    let files = folder.join("crashed").join(HOLD);
    std::fs::create_dir_all(files.join("d")).unwrap();
    std::fs::write(files.join("d/a.txt"), b"x").unwrap();
    let markers = HoldMarkers::begin(&files, device).unwrap();
    if stuck {
        let locked = std::fs::Permissions::from_mode(0o500);
        std::fs::set_permissions(files.join("d"), locked).unwrap();
    }
    (files, markers)
}

fn refuses(registry: &Arc<Registry>, device: &str) -> bool {
    let agent = Arc::new(Agent::default());
    registry.wrap("next".into(), device.into(), agent).is_none()
}

#[tokio::test]
async fn a_leftover_that_cannot_be_deleted_keeps_its_device_out() {
    let folder = tempfile::tempdir().unwrap();
    let (files, _) = crashed_hold(folder.path(), "A", true);
    let first = registry(folder.path());
    assert_eq!(first.leftovers_kept(), 1);
    assert!(first.is_quarantined("A"));
    assert!(refuses(&first, "A"));
    assert_eq!(
        unavailable_reason(&first, "A").as_deref(),
        Some(QUARANTINED)
    );
    // A shutdown deletes no files, and other devices are not concerned.
    assert!(reason_in_state(&first, "A", "shutdown").is_some());
    assert!(!refuses(&first, "B"));
    // The next start tries again.
    std::fs::set_permissions(files.join("d"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let second = registry(folder.path());
    assert_eq!(second.leftovers_kept(), 0);
    assert!(!second.is_quarantined("A"));
    assert!(!refuses(&second, "A"));
    assert!(!folder.path().join("crashed").exists());
}

#[tokio::test]
async fn an_operation_that_ran_at_the_crash_keeps_its_device_out() {
    let folder = tempfile::tempdir().unwrap();
    let (files, markers) = crashed_hold(folder.path(), "A", false);
    markers.running(Duration::from_secs(180), true).unwrap();
    let first = registry(folder.path());
    assert!(!files.exists(), "the files go at once");
    assert!(refuses(&first, "A"));
    assert_eq!(
        unavailable_reason(&first, "A").as_deref(),
        Some(QUARANTINED_UNSURE)
    );
    // Another start before the time passed knows it too.
    let second = registry(folder.path());
    assert_eq!(second.leftovers_kept(), 1);
    assert!(second.is_quarantined("A"));
    // A device that was shut down is free, now and after a restart.
    assert_eq!(reason_in_state(&second, "A", "shutdown"), None);
    assert!(!refuses(&second, "A"));
    let third = registry(folder.path());
    assert_eq!(third.leftovers_kept(), 0);
    assert!(!third.is_quarantined("A"));
}

#[tokio::test]
async fn a_restart_that_ran_at_the_crash_outlasts_its_own_shutdown() {
    let folder = tempfile::tempdir().unwrap();
    let (_, markers) = crashed_hold(folder.path(), "A", false);
    markers.restarts();
    markers.running(Duration::from_secs(180), true).unwrap();
    let next = registry(folder.path());
    let reason = Some(QUARANTINED_RESTART.to_owned());
    for state in ["shutdown", "booting", "booted", "shutdown"] {
        assert_eq!(reason_in_state(&next, "A", state), reason, "{state}");
    }
    assert!(refuses(&next, "A"));
    // Its time ends the wait.
    std::fs::write(markers.running_marker(), "restart 1").unwrap();
    let later = registry(folder.path());
    assert_eq!(later.leftovers_kept(), 0);
    assert!(!refuses(&later, "A"));
}

#[tokio::test]
async fn a_marker_says_how_long_a_device_stays_out() {
    let cases = [
        // Its time passed.
        ("1", None),
        // The clock was set back since: no operation takes that long.
        ("99999999999", Some(QUARANTINED_UNSURE)),
        ("restart 1", None),
        ("restart 99999999999", Some(QUARANTINED_RESTART)),
        ("shutdown", Some(QUARANTINED_TIMED_OUT)),
        ("restart shutdown", Some(QUARANTINED_RESTART_TIMED_OUT)),
        // Cut short or damaged: it may have been a restart's.
        ("", Some(QUARANTINED_RESTART_TIMED_OUT)),
        ("soon", Some(QUARANTINED_RESTART_TIMED_OUT)),
        ("restart ", Some(QUARANTINED_RESTART_TIMED_OUT)),
    ];
    for (text, reason) in cases {
        let folder = tempfile::tempdir().unwrap();
        let (_, markers) = crashed_hold(folder.path(), "A", false);
        std::fs::write(markers.running_marker(), text).unwrap();
        let registry = registry(folder.path());
        assert_eq!(
            unavailable_reason(&registry, "A").as_deref(),
            reason,
            "{text:?}"
        );
        assert_eq!(registry.leftovers_kept(), usize::from(reason.is_some()));
    }
}

#[tokio::test]
async fn a_live_hold_leaves_what_the_next_start_needs() {
    let folder = tempfile::tempdir().unwrap();
    let (registry, _inner, _device, agent, _opener) =
        hold_with_operation(folder.path(), Some(Duration::from_secs(1))).await;
    // What the disk would hold if this process ended now, as another process would find it.
    let names: Vec<_> = std::fs::read_dir(registry.session_folder())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().is_file())
        .collect();
    let crashed = tempfile::tempdir().unwrap();
    let session = crashed.path().join("crashed");
    std::fs::create_dir(&session).unwrap();
    for entry in names {
        std::fs::copy(entry.path(), session.join(entry.file_name())).unwrap();
        // No name on the disk tells the device's id.
        assert!(!entry.file_name().to_string_lossy().contains("device"));
    }
    let next = super::registry(crashed.path());
    assert_eq!(
        unavailable_reason(&next, "device").as_deref(),
        Some(QUARANTINED_UNSURE)
    );
    agent.release().await;
    assert!(!registry.is_quarantined("device"));
    assert_eq!(digest("device").len(), 64);
}

/// A device whose operations end at once, with an end that may not be known.
struct Ends(Outcome);

#[async_trait::async_trait]
impl LeaseDevice for Ends {
    async fn run(&self, _operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        self.0
    }
}

#[tokio::test]
async fn an_operation_without_a_known_end_keeps_the_device_after_the_hold() {
    for (end, reason) in [
        (End::Known, None),
        (End::Stopped, Some(QUARANTINED_UNSURE)),
        (End::TimedOut, Some(QUARANTINED_TIMED_OUT)),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let registry = registry(folder.path());
        let code = Code::DeviceFailed;
        let inner = Arc::new(Agent {
            device: Some(Arc::new(Ends(Outcome { code, end }))),
            ..Agent::default()
        });
        let agent = registry
            .wrap("circuit".into(), "device".into(), inner)
            .unwrap();
        agent.claim().await.unwrap();
        let (opener, _drive) = deliver(&registry, "circuit").await;
        let stored = put(&opener, "a.mov", EntryKind::File, b"x", false).await;
        assert_eq!(stored.code, Code::Ok);
        let add = Head::AddMedia {
            name: "a.mov".into(),
        };
        let (_, answer) = ask(&opener, add).await;
        assert_eq!(answer.code, code);
        // The hold itself goes on.
        assert!(!registry.is_quarantined("device"));
        agent.release().await;
        assert_eq!(
            unavailable_reason(&registry, "device").as_deref(),
            reason,
            "{end:?}"
        );
        assert_eq!(reason_in_state(&registry, "device", "shutdown"), None);
        assert!(!refuses(&registry, "device"));
        let left = std::fs::read_dir(registry.session_folder()).unwrap();
        assert_eq!(left.count(), 1, "only the lock file is left");
    }
}

#[tokio::test]
async fn a_stopping_tether_waits_until_its_holds_are_cleaned_up() {
    let folder = tempfile::tempdir().unwrap();
    let (registry, inner, device, agent, _opener) =
        hold_with_operation(folder.path(), Some(Duration::from_secs(1))).await;
    // An ended circuit releases its device in a task of its own.
    tokio::spawn(async move { agent.release().await });
    registry.wait_for_releases(STOP_LIMIT).await;
    assert!(device.finished.load(Ordering::SeqCst));
    assert!(inner.released.load(Ordering::SeqCst));
    let left = std::fs::read_dir(registry.session_folder()).unwrap();
    assert_eq!(left.count(), 1, "only the lock file is left");
}
