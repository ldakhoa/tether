use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use tether_components::testing::{ABI, StandIns};
use tether_components::{
    Cancel, Component, Done, Install, LicenceBy, Manager, Outcome, Phase, Platform, Reason,
    Refusal, Row, RowState, note_place,
};

struct Mac {
    root: tempfile::TempDir,
    tools: StandIns,
    manager: Arc<Manager>,
    cancel: Cancel,
}

fn ios(version: &str) -> Component {
    Component::parse(Platform::Ios, version, None).unwrap()
}

fn android(level: &str) -> Component {
    Component::parse(Platform::Android, level, None).unwrap()
}

impl Mac {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let tools = StandIns::new(root.path());
        let manager = Arc::new(Manager::new(tools.tools(), root.path().join("a/state")));
        Self {
            root,
            tools,
            manager,
            cancel: Cancel::default(),
        }
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("a/state")
    }

    /// Another process of the same account, as far as the state folder can tell.
    fn other(&self) -> Manager {
        Manager::new(self.tools.tools(), self.state())
    }

    fn install_with(
        &self,
        component: &Component,
        limit: Duration,
        accept: Option<LicenceBy>,
    ) -> Result<Done, Refusal> {
        let options = Install {
            limit,
            accept_licences: accept,
            cancel: &self.cancel,
            for_booking: false,
        };
        self.manager.install(component, None, &options, &mut |_| ())
    }

    fn install(&self, component: &Component) -> Result<Done, Refusal> {
        self.install_with(component, Duration::from_secs(60), None)
    }

    fn remove(&self, component: &Component) -> Result<Done, Refusal> {
        self.manager
            .remove(component, None, false, &self.cancel, &mut |_| ())
    }

    fn list(&self, platform: Platform) -> Result<Vec<Row>, Refusal> {
        self.manager.list(platform, &self.cancel)
    }

    fn operation(&self) -> PathBuf {
        self.state().join("ios.operation.json")
    }

    fn reason(result: Result<Done, Refusal>) -> Reason {
        result.unwrap_err().reason
    }
}

#[test]
fn a_component_is_installed_listed_as_tethers_and_removed() {
    let mac = Mac::new();
    for (component, platform) in [
        (ios("26.0"), Platform::Ios),
        (android("35"), Platform::Android),
    ] {
        let done = mac.install(&component).unwrap();
        assert_eq!(done.outcome, Outcome::Installed);
        let row = &mac.list(platform).unwrap()[0];
        assert_eq!(row.state, RowState::Installed);
        assert!(row.installed_at.is_some());
        assert!(row.size_bytes > 0);
        let again = mac.install(&component).unwrap();
        assert_eq!(again.outcome, Outcome::AlreadyInstalled);
        let dry = mac
            .manager
            .remove(&component, None, true, &mac.cancel, &mut |_| ());
        assert_eq!(dry.unwrap().outcome, Outcome::WouldRemove);
        assert_eq!(mac.remove(&component).unwrap().outcome, Outcome::Removed);
        assert!(mac.list(platform).unwrap().is_empty());
        assert_eq!(
            mac.remove(&component).unwrap().outcome,
            Outcome::NotInstalled
        );
    }
    assert_eq!(
        mac.tools.changes(),
        [
            "xcodebuild -downloadPlatform iOS -buildVersion 26.0".to_owned(),
            "xcrun simctl runtime delete 00000000-0000-4000-9000-000000000001".into(),
            format!(
                "sdkmanager --sdk_root={}/sdk --install system-images;android-35;google_apis;{ABI}",
                mac.tools.folder().display()
            ),
            format!(
                "sdkmanager --sdk_root={}/sdk --uninstall system-images;android-35;google_apis;{ABI}",
                mac.tools.folder().display()
            ),
        ]
    );
    // Everything written is private to the account.
    for entry in fs::read_dir(mac.state()).unwrap().flatten() {
        assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    assert_eq!(
        fs::metadata(mac.state()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn two_requests_for_one_component_make_one_run() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    let (joining, joined) = mpsc::channel();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| mac.install(&ios("26.0")));
        mac.tools.wait_for_call("xcodebuild");
        let second = scope.spawn(|| {
            let mut phases = Vec::new();
            let cancel = Cancel::default();
            let options = Install {
                limit: Duration::from_secs(60),
                accept_licences: None,
                cancel: &cancel,
                for_booking: false,
            };
            let done = mac.other().install(&ios("26"), None, &options, &mut |p| {
                phases.push(p.phase);
                if p.phase == Phase::Joined {
                    joining.send(()).unwrap();
                }
            });
            (done, phases)
        });
        joined.recv_timeout(Duration::from_secs(20)).unwrap();
        mac.tools.go();
        let first = first.join().unwrap().unwrap();
        assert_eq!((first.outcome, first.joined), (Outcome::Installed, false));
        let (second, phases) = second.join().unwrap();
        let second = second.unwrap();
        assert_eq!((second.outcome, second.joined), (Outcome::Installed, true));
        assert_eq!(phases, [Phase::Joined]);
    });
    assert_eq!(mac.tools.changes().len(), 1);
}

#[test]
fn another_component_waits_and_is_busy_at_its_limit() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    std::thread::scope(|scope| {
        let first = scope.spawn(|| mac.install(&ios("26.0")));
        mac.tools.wait_for_call("xcodebuild");
        let short = Duration::from_millis(50);
        let second = mac.install_with(&ios("18.5"), short, None);
        assert_eq!(Mac::reason(second), Reason::ComponentBusy);
        // A dry run does not wait, and the other platform is not affected.
        let dry = mac
            .manager
            .remove(&ios("18.5"), None, true, &mac.cancel, &mut |_| ());
        assert_eq!(Mac::reason(dry), Reason::ComponentBusy);
        assert!(mac.list(Platform::Android).unwrap().is_empty());
        mac.tools.go();
        first.join().unwrap().unwrap();
    });
    assert_eq!(mac.tools.changes().len(), 1);
}

// The deadline includes inventory and process startup. Give the stand-ins time to
// start their child even on a busy test runner.
const INSTALLER_TIMEOUT: Duration = Duration::from_secs(5);

fn assert_child_stopped(mac: &Mac) {
    let path = mac.tools.folder().join("child");
    let child = fs::read_to_string(&path).expect("the installer must have started its child");
    let child = rustix::process::Pid::from_raw(child.trim().parse().unwrap()).unwrap();
    // A child that has ended keeps its number until the system's first process takes note, which
    // some containers do only every few seconds. One that still runs would do so for good.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while rustix::process::test_kill_process(child).is_ok() {
        assert!(
            std::time::Instant::now() < deadline,
            "the installer's own child still runs"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::remove_file(path).unwrap();
}

#[test]
fn a_timeout_and_a_stop_end_the_installer_and_everything_it_started() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    let refusal = mac
        .install_with(&ios("26.0"), INSTALLER_TIMEOUT, None)
        .unwrap_err();
    assert_eq!(refusal.reason, Reason::InstallTimeout);
    assert!(refusal.started);
    assert_child_stopped(&mac);
    assert!(mac.list(Platform::Ios).unwrap().is_empty());

    std::thread::scope(|scope| {
        let running = scope.spawn(|| mac.install(&ios("18.5")));
        mac.tools
            .wait_for_call("xcodebuild -downloadPlatform iOS -buildVersion 18.5");
        mac.tools.wait_for_download();
        mac.cancel.set();
        assert_eq!(Mac::reason(running.join().unwrap()), Reason::Stopped);
        assert_child_stopped(&mac);
    });
}

#[test]
fn a_killed_android_installer_leaves_nothing_that_counts_as_installed() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    let properties = mac.tools.folder().join(format!(
        "sdk/system-images/android-35/google_apis/{ABI}/source.properties"
    ));
    let stop = Cancel::default();
    let options = Install {
        limit: Duration::from_secs(60),
        accept_licences: None,
        cancel: &stop,
        for_booking: false,
    };
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            mac.manager
                .install(&android("35"), None, &options, &mut |_| ())
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while !fs::read_to_string(&properties).is_ok_and(|text| text.ends_with('\n')) {
            assert!(Instant::now() < deadline, "no partial image");
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.set();
        assert_eq!(Mac::reason(running.join().unwrap()), Reason::Stopped);
    });
    let row = &mac.list(Platform::Android).unwrap()[0];
    assert_eq!((row.state, row.installed_at), (RowState::Incomplete, None));
    assert_eq!(
        Mac::reason(mac.remove(&android("35"))),
        Reason::ComponentNotOwned
    );
    mac.tools.mode("");
    assert_eq!(
        mac.install(&android("35")).unwrap().outcome,
        Outcome::Installed
    );
}

/// The installer keeps the lock when the Tether that started it is gone, and what it leaves is
/// not Tether's. The child process below stands for that Tether.
#[test]
fn an_installer_left_behind_keeps_its_turn_until_it_ends() {
    if let Ok(root) = std::env::var("COMPONENTS_TEST_ROOT") {
        let root = PathBuf::from(root);
        let tools = StandIns::new(&root);
        let cancel = Cancel::default();
        let options = Install {
            limit: Duration::from_secs(60),
            accept_licences: None,
            cancel: &cancel,
            for_booking: false,
        };
        let manager = Manager::new(tools.tools(), root.join("a/state"));
        let _ = manager.install(&ios("26.0"), None, &options, &mut |_| ());
        return;
    }
    let mac = Mac::new();
    mac.tools.mode("slow");
    let mut tether = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "an_installer_left_behind_keeps_its_turn_until_it_ends",
        ])
        .env("COMPONENTS_TEST_ROOT", mac.root.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    mac.tools.wait_for_download();
    tether.kill().unwrap();
    tether.wait().unwrap();
    let short = Duration::from_millis(100);
    let busy = mac.install_with(&ios("18.5"), short, None);
    assert_eq!(Mac::reason(busy), Reason::ComponentBusy);
    let (joining, waits) = mpsc::channel();
    std::thread::scope(|scope| {
        let joined = scope.spawn(|| {
            let options = Install {
                limit: Duration::from_secs(60),
                accept_licences: None,
                cancel: &mac.cancel,
                for_booking: false,
            };
            mac.manager.install(&ios("26.0"), None, &options, &mut |p| {
                if p.phase == Phase::Joined {
                    joining.send(()).unwrap();
                }
            })
        });
        waits.recv_timeout(Duration::from_secs(20)).unwrap();
        mac.tools.go();
        // Nobody recorded a result, so the request looked for itself.
        let done = joined.join().unwrap().unwrap();
        assert_eq!(done.outcome, Outcome::AlreadyInstalled);
    });
    assert_eq!(
        Mac::reason(mac.remove(&ios("26.0"))),
        Reason::ComponentNotOwned
    );
    assert_eq!(mac.tools.changes().len(), 1);
}

#[test]
fn failures_have_reasons_and_tool_output_stays_in_the_private_log() {
    let mac = Mac::new();
    for (mode, reason) in [
        ("fail", Reason::InstallFailed),
        ("unknown", Reason::ComponentUnknown),
        ("full", Reason::InsufficientDisk),
    ] {
        mac.tools.mode(mode);
        let refusal = mac.install(&ios("26.0")).unwrap_err();
        assert_eq!((refusal.reason, refusal.started), (reason, true), "{mode}");
        assert!(!refusal.message().contains("secret"));
    }
    mac.tools.mode("fail");
    let refusal = mac.install(&android("35")).unwrap_err();
    assert_eq!(refusal.reason, Reason::InstallFailed);
    let log = fs::read_to_string(mac.state().join("android.log")).unwrap();
    assert!(log.contains("secret tool output"));
    let last = fs::read_to_string(mac.state().join("android.last.json")).unwrap();
    assert!(!last.contains("secret"));

    let mut none = mac.tools.tools();
    none.xcodebuild = None;
    none.sdkmanager = None;
    let manager = Manager::new(none, mac.state());
    let options = Install {
        limit: Duration::from_secs(5),
        accept_licences: None,
        cancel: &mac.cancel,
        for_booking: false,
    };
    for component in [ios("26.0"), android("35")] {
        let refusal = manager
            .install(&component, None, &options, &mut |_| ())
            .unwrap_err();
        assert_eq!(
            (refusal.reason, refusal.started),
            (Reason::ToolsMissing, false)
        );
    }
}

#[test]
fn free_space_is_checked_before_and_during_the_download() {
    let mac = Mac::new();
    // 4 GiB stay free on every Mac, and 8 GB are for the runtime.
    mac.tools.set_free(8_000_000_000);
    let refusal = mac.install(&ios("26.0")).unwrap_err();
    assert_eq!(refusal.reason, Reason::InsufficientDisk);
    assert_eq!(refusal.missing_bytes, Some(4 << 30));
    assert!(!refusal.started);
    assert!(mac.tools.changes().is_empty());

    // A worker supervisor on this Mac keeps more.
    let workers = mac.root.path().join("workers");
    fs::create_dir(&workers).unwrap();
    note_place(&mac.state(), &workers, Some(30_000_000_000)).unwrap();
    mac.tools.set_free(31_000_000_000);
    let refusal = mac.install(&android("35")).unwrap_err();
    assert_eq!(refusal.missing_bytes, Some(1_000_000_000));

    mac.tools.set_free(100_000_000_000);
    mac.tools.mode("slow");
    std::thread::scope(|scope| {
        let running = scope.spawn(|| mac.install(&ios("26.0")));
        mac.tools.wait_for_call("xcodebuild");
        mac.tools.set_free(29_000_000_000);
        let refusal = running.join().unwrap().unwrap_err();
        assert_eq!(refusal.reason, Reason::InsufficientDisk);
        assert!(refusal.started);
    });
}

#[test]
fn a_licence_is_accepted_only_when_allowed() {
    let mac = Mac::new();
    mac.tools.ask_licence("android-sdk-license");
    let refusal = mac.install(&android("35")).unwrap_err();
    assert_eq!(refusal.reason, Reason::LicenceNotAccepted);
    assert_eq!(refusal.licence.as_deref(), Some("android-sdk-license"));
    assert!(!mac.state().join("licences.json").exists());
    let done = mac
        .install_with(
            &android("35"),
            Duration::from_secs(60),
            Some(LicenceBy::Setting),
        )
        .unwrap();
    assert_eq!(done.licences, ["android-sdk-license"]);
    let log = fs::read_to_string(mac.state().join("licences.json")).unwrap();
    assert!(log.contains("android-sdk-license accepted for android-35-google_apis"));
}

#[test]
fn a_component_that_appears_while_waiting_is_not_tethers() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    std::thread::scope(|scope| {
        let first = scope.spawn(|| mac.install(&ios("26.0")));
        mac.tools.wait_for_call("xcodebuild");
        let second = scope.spawn(|| mac.install(&ios("18.5")));
        std::thread::sleep(Duration::from_millis(400));
        mac.tools
            .add_runtime("00000000-0000-4000-8000-0000000000B1", "18.5", "Ready");
        mac.tools.go();
        first.join().unwrap().unwrap();
        let second = second.join().unwrap().unwrap();
        assert_eq!(second.outcome, Outcome::AlreadyInstalled);
    });
    assert_eq!(
        Mac::reason(mac.remove(&ios("18.5"))),
        Reason::ComponentNotOwned
    );
}

#[test]
fn a_component_somebody_replaced_is_no_longer_tethers() {
    let mac = Mac::new();
    mac.install(&android("35")).unwrap();
    let package = mac.tools.folder().join(format!(
        "sdk/system-images/android-35/google_apis/{ABI}/package.xml"
    ));
    fs::remove_file(&package).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    fs::write(&package, "<new/>").unwrap();
    assert_eq!(
        Mac::reason(mac.remove(&android("35"))),
        Reason::ComponentNotOwned
    );

    mac.install(&ios("26.0")).unwrap();
    fs::remove_file(
        mac.tools
            .folder()
            .join("runtimes/00000000-0000-4000-9000-000000000001"),
    )
    .unwrap();
    mac.tools
        .add_runtime("00000000-0000-4000-8000-0000000000B2", "26.0", "Ready");
    assert_eq!(
        Mac::reason(mac.remove(&ios("26.0"))),
        Reason::ComponentNotOwned
    );
    assert_eq!(mac.tools.changes().len(), 2, "nothing was removed");
}

#[test]
fn devices_of_every_kind_keep_a_component() {
    let mac = Mac::new();
    mac.install(&ios("26.0")).unwrap();
    mac.install(&android("35")).unwrap();
    let in_use = |component: &Component, tether, others| {
        let row = &mac.list(component.platform()).unwrap()[0];
        assert_eq!((row.devices.tether, row.devices.others), (tether, others));
        let refusal = mac.remove(component).unwrap_err();
        assert_eq!(refusal.reason, Reason::ComponentInUse);
        assert_eq!(refusal.devices, Some(tether + others));
    };
    // A dry run found nothing in the way, and then devices appear.
    let dry = mac
        .manager
        .remove(&ios("26.0"), None, true, &mac.cancel, &mut |_| ());
    assert_eq!(dry.unwrap().outcome, Outcome::WouldRemove);
    mac.tools.simulators(None, "26.0", 2);
    in_use(&ios("26.0"), 0, 2);

    // A disposable worker's devices, in the state folder its supervisor noted.
    let daemon = mac.root.path().join("workers/slots/1/daemon");
    let set = daemon.join("FleetDevices");
    fs::create_dir_all(set.join("00000000-0000-4000-8000-00000000A001")).unwrap();
    mac.tools.simulators(Some(&set), "26.0", 1);
    note_place(&mac.state(), &mac.root.path().join("workers"), None).unwrap();
    in_use(&ios("26.0"), 1, 2);
    mac.tools
        .emulator(Some(&daemon.join("FleetAVDs")), "Fleet-CI-1", 35);
    in_use(&android("35"), 1, 0);
    mac.tools.emulator(None, "Phone", 34);
    in_use(&android("35"), 1, 0);
    mac.tools.emulator(None, "Tablet", 35);
    in_use(&android("35"), 1, 1);
    // One whose configuration cannot be read may use any image.
    fs::create_dir(mac.tools.folder().join("avd/Broken.avd")).unwrap();
    in_use(&android("35"), 1, 2);

    // A running simulator of a set nobody noted.
    fs::remove_dir_all(mac.root.path().join("workers")).unwrap();
    mac.tools.simulators(None, "26.0", 0);
    fs::write(
        mac.tools.folder().join("processes"),
        format!(
            "/sbin/launchd\n{}/Volumes/1/RuntimeRoot/sbin/launchd_sim\n",
            mac.tools.folder().display()
        ),
    )
    .unwrap();
    in_use(&ios("26.0"), 0, 1);
    assert_eq!(mac.tools.changes().len(), 2);
}

#[test]
fn a_set_that_cannot_be_read_stops_a_removal() {
    let mac = Mac::new();
    mac.install(&ios("26.0")).unwrap();
    fs::write(mac.tools.folder().join("devices.json"), "not json").unwrap();
    assert_eq!(Mac::reason(mac.remove(&ios("26.0"))), Reason::ToolsMissing);
    assert_eq!(mac.tools.changes().len(), 1);
}

#[test]
fn a_failed_removal_says_so_and_keeps_the_record() {
    let mac = Mac::new();
    mac.install(&ios("26.0")).unwrap();
    let flag = mac.tools.folder().join("delete-fails");
    fs::write(&flag, "").unwrap();
    let refusal = mac.remove(&ios("26.0")).unwrap_err();
    assert_eq!(
        (refusal.reason, refusal.started),
        (Reason::RemoveFailed, true)
    );
    fs::remove_file(flag).unwrap();
    assert_eq!(mac.remove(&ios("26.0")).unwrap().outcome, Outcome::Removed);
}

#[test]
fn an_unfinished_runtime_is_not_installed_and_a_loose_folder_is_refused() {
    let mac = Mac::new();
    mac.tools
        .add_runtime("00000000-0000-4000-8000-0000000000B3", "26.0", "Verifying");
    assert_eq!(
        mac.list(Platform::Ios).unwrap()[0].state,
        RowState::Incomplete
    );
    fs::set_permissions(mac.state(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        Mac::reason(mac.install(&ios("26.0"))),
        Reason::StateUnusable
    );
}

#[test]
fn a_joining_request_gives_up_at_its_own_limit() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    std::thread::scope(|scope| {
        let first = scope.spawn(|| mac.install(&ios("26.0")));
        mac.tools.wait_for_call("xcodebuild");
        let started = Instant::now();
        let short = Duration::from_millis(100);
        let second = mac.install_with(&ios("26.0"), short, None).unwrap_err();
        assert_eq!(second.reason, Reason::InstallTimeout);
        assert!(second.started && second.joined);
        assert!(started.elapsed() < Duration::from_secs(5));
        mac.tools.go();
        assert_eq!(first.join().unwrap().unwrap().outcome, Outcome::Installed);
    });
}

#[test]
fn a_removal_that_ran_is_never_reported_as_refused() {
    let mac = Mac::new();
    mac.tools
        .add_runtime("00000000-0000-4000-8000-0000000000B1", "18.5", "Ready");
    // The tool removes the runtime, and then the list cannot be read.
    mac.install(&ios("26.0")).unwrap();
    let devices = mac.tools.folder().join("devices.json");
    let refusal = mac
        .manager
        .remove(&ios("26.0"), None, false, &mac.cancel, &mut |_| {
            fs::write(&devices, "not json").unwrap();
        })
        .unwrap_err();
    assert_eq!(
        (refusal.reason, refusal.started),
        (Reason::ToolsMissing, true)
    );
    assert!(!mac.operation().exists());
    fs::write(&devices, r#"{"devices":{}}"#).unwrap();
    assert_eq!(
        mac.remove(&ios("26.0")).unwrap().outcome,
        Outcome::NotInstalled
    );

    // The record cannot be written: the runtime is gone all the same.
    mac.install(&ios("26.0")).unwrap();
    let record = mac.state().join("ios.installed.json");
    let done = mac
        .manager
        .remove(&ios("26.0"), None, false, &mac.cancel, &mut |_| {
            fs::remove_file(&record).unwrap();
            fs::create_dir(&record).unwrap();
        });
    assert_eq!(done.unwrap().outcome, Outcome::Removed);
    assert!(!mac.operation().exists());
}

#[test]
fn a_stop_ends_a_removal_that_waits_for_its_turn() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            let options = Install {
                limit: Duration::from_secs(60),
                accept_licences: None,
                cancel: &Cancel::default(),
                for_booking: false,
            };
            mac.other()
                .install(&ios("26.0"), None, &options, &mut |_| ())
        });
        mac.tools.wait_for_call("xcodebuild");
        let waiting = scope.spawn(|| mac.remove(&ios("18.5")));
        std::thread::sleep(Duration::from_millis(400));
        let stopped = Instant::now();
        mac.cancel.set();
        let refusal = waiting.join().unwrap().unwrap_err();
        assert!(stopped.elapsed() < Duration::from_secs(5));
        assert_eq!((refusal.reason, refusal.started), (Reason::Stopped, false));
        mac.tools.go();
        first.join().unwrap().unwrap();
    });
}

#[test]
fn a_stopped_removal_is_left_to_finish_and_keeps_its_turn() {
    let mac = Mac::new();
    mac.install(&ios("26.0")).unwrap();
    mac.tools.simctl("delete-slow");
    std::thread::scope(|scope| {
        let removal = scope.spawn(|| mac.remove(&ios("26.0")));
        mac.tools.wait_for_call("xcrun simctl runtime delete");
        let stopped = Instant::now();
        mac.cancel.set();
        let refusal = removal.join().unwrap().unwrap_err();
        assert!(stopped.elapsed() < Duration::from_secs(10));
        assert_eq!((refusal.reason, refusal.started), (Reason::Stopped, true));
    });
    assert!(mac.operation().exists());
    // The next start waits for the tool, and then sees what it did.
    let cancel = Cancel::default();
    let next = mac.other();
    let busy = next.remove(&ios("26.0"), None, true, &cancel, &mut |_| ());
    assert_eq!(Mac::reason(busy), Reason::ComponentBusy);
    mac.tools.go();
    let done = next.remove(&ios("26.0"), None, false, &cancel, &mut |_| ());
    assert_eq!(done.unwrap().outcome, Outcome::NotInstalled);
    assert!(!mac.operation().exists());
}
