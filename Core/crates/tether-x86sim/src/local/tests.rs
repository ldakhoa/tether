use std::fs;
use std::os::unix::fs::symlink;

use tether_core::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use tether_core::app_files::AppContainer;
use tether_core::locale::DeviceLocale;
use tether_core::model::{
    AppLaunchOptions, DeviceUtility, HardwareButton, HidKey, KeyModifiers, Keystroke, LogEntry,
    LogFilter, Point,
};
use tether_core::settings::{Appearance, ContentSize, DeviceSetting, GeoLocation};

use crate::recording::Recordings;
use tether_core::host::RecordingService;

use super::*;

const WORK: &str = "device-a64-work";

fn setup() -> (tempfile::TempDir, LocalSimulators) {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().canonicalize().unwrap();
    let program = folder.join("x86sim");
    // A link and no copy: Linux refuses to run a file that a test on another thread still has open
    // for writing in a process it is starting.
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/launcher.py");
    symlink(fixture, &program).unwrap();
    let scratch = folder.join("scratch");
    fs::create_dir(&scratch).unwrap();
    (root, LocalSimulators::new(program, scratch))
}

fn events(root: &tempfile::TempDir) -> String {
    fs::read_to_string(root.path().join("events")).unwrap()
}

#[tokio::test]
async fn lists_a_persons_iphones_and_ipads_and_no_fleet_workers() {
    let (_root, simulators) = setup();
    let devices = simulators.devices(true).await.unwrap();
    let rows: Vec<_> = devices
        .iter()
        .map(|d| (d.name.as_str(), d.platform, d.os_version.as_str(), d.state))
        .collect();
    let off = DeviceState::Shutdown;
    assert_eq!(
        rows,
        [
            ("Work", DevicePlatform::Ios, "27.2", off),
            ("Tablet", DevicePlatform::IpadOs, "27.2", off),
        ]
    );
    let worker = "device-a64-tethertest-0123456789abc";
    assert_eq!(
        simulators.boot(worker).await,
        Err(DeviceError::DeviceNotFound(worker.into()))
    );
}

#[tokio::test]
async fn starts_a_simulator_and_controls_that_one_only() {
    let (root, simulators) = setup();
    assert_eq!(
        simulators.open_session(WORK).await.err(),
        Some(DeviceError::NotBooted("Work".into()))
    );
    simulators.boot(WORK).await.unwrap();
    let states: Vec<_> = simulators.devices(false).await.unwrap();
    assert_eq!(states[0].state, DeviceState::Booted);
    assert_eq!(states[1].state, DeviceState::Shutdown);

    let session = simulators.open_session(WORK).await.unwrap();
    assert_eq!(
        session.ui_tree().await.unwrap().children[0]
            .label
            .as_deref(),
        Some("Sign In")
    );
    session.tap(Point::new(40., 100.)).await.unwrap();
    assert!(session.tap(Point::new(100., 50.)).await.is_err());
    let sent = input(&root, 2).await;
    assert_eq!(
        sent,
        ["touch down 0.40000 0.50000", "touch up 0.40000 0.50000"]
    );
    let again = simulators.open_session(WORK).await.unwrap();
    assert_eq!(
        again.ui_tree().await.unwrap().children[0].label.as_deref(),
        Some("Done")
    );
    let log = events(&root);
    assert!(!log.contains("\"tap\""), "a touch is no command");
    let sent = fs::read_to_string(root.path().join(WORK).join("input")).unwrap();
    assert_eq!(
        sent,
        "touch down 0.40000 0.50000\ntouch up 0.40000 0.50000\n"
    );
    assert_eq!(log.matches("\"screenshot\"").count(), 1, "measured once");
    assert!(!log.contains("tablet"));

    // Starting one that runs leaves it as it is.
    simulators.boot(WORK).await.unwrap();
    assert_eq!(events(&root).matches("\"start\"").count(), 1);

    simulators.shutdown(WORK).await.unwrap();
    simulators.shutdown(WORK).await.unwrap();
    assert_eq!(events(&root).matches("\"stop\"").count(), 1);
    let devices = simulators.devices(false).await.unwrap();
    assert_eq!(devices[0].state, DeviceState::Shutdown);
    assert!(simulators.open_session(WORK).await.is_err());
}

#[tokio::test]
async fn a_device_made_anew_at_the_same_path_gets_a_session_of_its_own() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let old = simulators.open_session(WORK).await.unwrap();
    let folder = root.path().join(WORK);
    fs::rename(&folder, root.path().join("moved")).unwrap();
    fs::create_dir(&folder).unwrap();
    assert_eq!(
        old.tap(Point::new(40., 100.)).await,
        Err(DeviceError::Cancelled)
    );
    assert_eq!(
        old.settings().await.unwrap_err(),
        DeviceError::Cancelled,
        "its settings are another simulator's now"
    );
    simulators.boot(WORK).await.unwrap();
    let new = simulators.open_session(WORK).await.unwrap();
    new.tap(Point::new(40., 100.)).await.unwrap();
    input(&root, 2).await;
    assert!(!root.path().join("moved/input").exists());
}

#[tokio::test]
async fn a_paused_simulator_says_why_it_cannot_be_used() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    fs::write(root.path().join("paused"), "").unwrap();
    let devices = simulators.devices(true).await.unwrap();
    assert_eq!(devices[0].state, DeviceState::Unavailable);
    assert!(
        devices[0]
            .unavailability_reason
            .as_deref()
            .unwrap()
            .contains("paused")
    );
    assert!(simulators.open_session(WORK).await.is_err());
}

/// The input the phone got, once it has read `count` lines of it from its socket.
async fn input(root: &tempfile::TempDir, count: usize) -> Vec<String> {
    for _ in 0..500 {
        let read = fs::read_to_string(root.path().join(WORK).join("input")).unwrap_or_default();
        if read.ends_with('\n') && read.lines().count() >= count {
            return read.lines().map(str::to_owned).collect();
        }
        // real-time: another process writes the file.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the phone got less input than {count} lines");
}

/// The launcher commands about a phone, in order.
fn commands(root: &tempfile::TempDir) -> Vec<String> {
    events(root)
        .lines()
        .map(|line| serde_json::from_str::<Vec<String>>(line).unwrap())
        .filter(|line| line[0] == "--phone")
        .map(|line| line[2..].join(" "))
        .collect()
}

#[tokio::test]
async fn keys_and_buttons_go_to_the_socket_and_text_to_the_launcher() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let session = simulators.open_session(WORK).await.unwrap();
    let mut modifiers = KeyModifiers::COMMAND;
    modifiers.insert(KeyModifiers::SHIFT);
    session
        .press(Keystroke::new(HidKey(0x04), modifiers))
        .await
        .unwrap();
    session.press_button(HardwareButton::Home).await.unwrap();
    session.type_text("-5 °C").await.unwrap();
    let commands = commands(&root);
    assert_eq!(
        input(&root, 8).await,
        [
            "key down 225",
            "key down 227",
            "key down 4",
            "key up 4",
            "key up 227",
            "key up 225",
            "button home down",
            "button home up",
        ]
    );
    assert_eq!(
        commands[commands.len() - 2..],
        ["key 0x2d --after none", "type 5 °C --after none"]
    );
}

const NOTES: &str = "com.example.notes";

#[tokio::test]
async fn settings_are_read_back_as_they_were_changed() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let session = simulators.open_session(WORK).await.unwrap();
    let before = session.settings().await.unwrap();
    assert_eq!(before.appearance, Some(Appearance::Light));
    assert_eq!(before.show_borders, Some(false));
    assert_eq!(
        before.reduce_motion, None,
        "this runtime has no such setting"
    );
    for setting in [
        DeviceSetting::Appearance(Appearance::Dark),
        DeviceSetting::ContentSize(ContentSize::AccessibilityLarge),
        DeviceSetting::IncreaseContrast(true),
        DeviceSetting::ShowBorders(true),
        DeviceSetting::SlowAnimations(true),
    ] {
        session.apply_setting(setting).await.unwrap();
    }
    let lake = GeoLocation::new(-45.03, 168.66);
    session.set_simulated_location(Some(lake)).await.unwrap();
    let after = session.settings().await.unwrap();
    assert_eq!(after.appearance, Some(Appearance::Dark));
    assert_eq!(after.content_size, Some(ContentSize::AccessibilityLarge));
    assert_eq!(after.increase_contrast, Some(true));
    assert_eq!(after.show_borders, Some(true));
    assert_eq!(after.slow_animations, Some(true));
    assert_eq!(after.simulated_location, Some(lake));
    assert_eq!(
        session.apply_setting(DeviceSetting::Volume(0.5)).await,
        Err(DeviceError::Unsupported(
            "changing volume on a simulator on Linux".into()
        ))
    );

    session
        .play_route(&[lake, before_lake()], 12.5)
        .await
        .unwrap();
    session.set_simulated_location(None).await.unwrap();
    assert_eq!(session.settings().await.unwrap().simulated_location, None);
    let commands = commands(&root);
    let of = |name: &str| -> Vec<_> {
        let ours = commands.iter().filter(|line| line.starts_with(name));
        ours.map(String::as_str).collect()
    };
    assert_eq!(
        of("location"),
        [
            "location set -45.03,168.66",
            "location start --speed=12.5 -45.03,168.66 -45,168.5",
            "location clear",
        ]
    );
}

fn before_lake() -> GeoLocation {
    GeoLocation::new(-45.0, 168.5)
}

#[tokio::test]
async fn an_apps_actions_become_commands_and_a_refusal_keeps_its_reason() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let session = simulators.open_session(WORK).await.unwrap();
    let options = AppLaunchOptions {
        terminate_running: true,
        arguments: vec!["-Demo".into(), "1".into()],
        environment: [("LAKE".to_owned(), "blue water".to_owned())].into(),
        ..Default::default()
    };
    assert_eq!(session.launch_app(NOTES, &options).await, Ok(Some(412)));
    assert_eq!(session.running_apps().await.unwrap(), [NOTES]);
    let payload = br#"{"aps":{"alert":"Hi"}}"#;
    session
        .send_push_notification(payload, NOTES)
        .await
        .unwrap();
    let change = PermissionChange::Grant;
    let grant = |service| session.change_permission(change, service, Some(NOTES));
    grant(PrivacyService::Camera).await.unwrap();
    assert_eq!(
        grant(PrivacyService::Siri).await,
        Err(DeviceError::OperationFailed(format!(
            "TCC refused kTCCServiceSiri for {NOTES}"
        )))
    );
    let bar = StatusBarOverride {
        time: Some("9:41".into()),
        battery_level: Some(100),
        operator_name: Some(String::new()),
        ..Default::default()
    };
    session.set_status_bar_override(Some(&bar)).await.unwrap();
    session.set_status_bar_override(None).await.unwrap();
    session.open_url("notes://new").await.unwrap();
    assert!(session.open_url("--help").await.is_err());
    session.reset_keychain().await.unwrap();
    session.toggle_keyboard().await.unwrap();
    session.clear_app_data(NOTES).await.unwrap();
    for app in ["--json", "a b", ""] {
        assert!(session.clear_app_data(app).await.is_err(), "{app}");
    }
    let commands = commands(&root);
    let expected = [
        "launch --terminate-running-process --env=LAKE=blue water com.example.notes -Demo 1",
        "privacy grant camera com.example.notes",
        "status_bar override --time=9:41 --operatorName= --batteryLevel=100",
        "status_bar clear",
        "openurl notes://new",
        "keychain reset",
        "keyboard software toggle",
        "terminate com.example.notes",
    ];
    for command in expected {
        assert!(commands.iter().any(|line| line == command), "{command}");
    }
    let memory = fs::read_to_string(root.path().join(WORK).join("memory")).unwrap();
    assert!(
        memory.contains(r#""push": {"aps": {"alert": "Hi"}}"#),
        "{memory}"
    );
}

#[tokio::test]
async fn an_apps_files_and_preferences_are_its_own() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let session = simulators.open_session(WORK).await.unwrap();
    let source = root.path().join("note.txt");
    fs::write(&source, "swim").unwrap();
    let own = AppContainer::Data;
    let put = session.push_app_file(NOTES, &own, "Documents/note.txt", &source);
    put.await.unwrap();
    let files = session
        .list_app_files(NOTES, &own, "Documents")
        .await
        .unwrap();
    assert_eq!((files[0].name.as_str(), files[0].size), ("note.txt", 4));
    let out = root.path().join("out.txt");
    let pull = session.pull_app_file(NOTES, &own, "Documents/note.txt", &out, None);
    assert_eq!(pull.await, Ok(4));
    let saved = session.download_app_data(NOTES, root.path()).await.unwrap();
    assert_eq!(
        fs::read(saved.join("AppData/Documents/note.txt")).unwrap(),
        b"swim"
    );

    let group = format!("group.{NOTES}");
    let value = serde_json::json!({"lakes": ["Wanaka"], "deep": 2.5});
    let set = session.set_user_default(NOTES, Some(&group), "trip", &value);
    set.await.unwrap();
    session
        .set_user_default(NOTES, None, "count", &3.into())
        .await
        .unwrap();
    let domains = session.user_defaults(NOTES, None).await.unwrap();
    assert_eq!(domains.len(), 2);
    assert_eq!(domains[0].domain.name, NOTES);
    assert_eq!(domains[0].entries["count"], 3);
    assert_eq!(domains[1].domain.name, group);
    assert_eq!(domains[1].entries["trip"], value);
    let remove = || session.remove_user_default(NOTES, None, "count");
    assert_eq!(remove().await, Ok(true));
    assert_eq!(remove().await, Ok(false));
    let other = session.user_defaults(NOTES, Some("group.other")).await;
    assert!(other.unwrap_err().to_string().contains(&group));
    let missing = session.user_defaults("com.example.none", None).await;
    assert!(missing.unwrap_err().to_string().contains("not installed"));
}

#[tokio::test]
async fn the_clipboard_the_language_and_the_sensors_work() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let session = simulators.open_session(WORK).await.unwrap();
    assert_eq!(session.clipboard_unavailable(), None);
    session.set_clipboard_text("Hồ Gươm\n").await.unwrap();
    assert_eq!(session.clipboard_text().await.unwrap(), "Hồ Gươm\n");
    // Nothing is selected, so nothing new comes and what was there stays.
    assert_eq!(session.copy_selection(false).await, Ok(None));
    assert_eq!(session.clipboard_text().await.unwrap(), "Hồ Gươm\n");
    session.paste_text("pasted", true).await.unwrap();
    assert_eq!(
        session.pasteboard_text().await.unwrap().as_deref(),
        Some("pasted")
    );
    let input = input(&root, 8).await;
    let pressed: Vec<_> = input.iter().filter(|line| line.contains("down")).collect();
    assert_eq!(
        pressed,
        ["key down 227", "key down 6", "key down 227", "key down 25"]
    );

    let vietnam = Some("VN".to_owned());
    let english = DeviceLocale::new("en", vietnam.clone());
    assert_eq!(session.locale().await, Ok(english));
    let vietnamese = DeviceLocale::new("vi", vietnam);
    session.set_locale(&vietnamese).await.unwrap();
    assert_eq!(session.locale().await, Ok(vietnamese));

    let set = async |action: &str, value: Option<&str>| {
        let request = DeviceUtility::Setting {
            action: action.into(),
            value: value.map(str::to_owned),
            bundle_id: None,
        };
        session.device_utility(&request).await
    };
    assert_eq!(set("biometric_enrolled", None).await.unwrap(), "false");
    set("face_id", Some("enroll")).await.unwrap();
    assert_eq!(set("biometric_enrolled", None).await.unwrap(), "true");
    set("face_id", Some("match")).await.unwrap();
    assert!(set("face_id", Some("maybe")).await.is_err());
    assert_eq!(set("timezone_read", None).await.unwrap(), "");
    set("timezone", Some("Asia/Ho_Chi_Minh")).await.unwrap();
    assert_eq!(
        set("timezone_read", None).await.unwrap(),
        "Asia/Ho_Chi_Minh"
    );
    set("timezone", Some("reset")).await.unwrap();
    assert_eq!(set("timezone_read", None).await.unwrap(), "");
    assert!(set("timezone", Some("../etc/passwd")).await.is_err());
    assert!(matches!(
        set("contacts_list", None).await,
        Err(DeviceError::Unsupported(_))
    ));
}

#[tokio::test]
async fn the_newest_log_lines_come_oldest_first() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let session = simulators.open_session(WORK).await.unwrap();
    let all = LogFilter::default();
    let minute = Duration::from_secs(60);
    let messages =
        |lines: Vec<LogEntry>| -> Vec<_> { lines.into_iter().map(|line| line.message).collect() };
    let lines = session.recent_logs(&all, minute, 2).await.unwrap();
    assert_eq!(messages(lines), ["second", "third"]);
    let first = LogFilter {
        message_contains: Some("FIRST".into()),
        ..all
    };
    let lines = session.recent_logs(&first, minute, 2).await.unwrap();
    assert_eq!(messages(lines), ["first"]);
    let commands = commands(&root);
    let shown: Vec<_> = commands
        .iter()
        .filter(|line| line.contains(" log "))
        .collect();
    assert_eq!(
        shown,
        [
            "spawn log show --style ndjson --last 30s",
            "spawn log show --style ndjson --last 60s --predicate eventMessage CONTAINS[c] \"FIRST\"",
        ]
    );
}

#[tokio::test]
async fn simulators_are_made_copied_renamed_and_removed() {
    let (root, simulators) = setup();
    let catalog = simulators.simulator_catalog().await.unwrap();
    let names: Vec<_> = catalog.models.iter().map(|one| one.name.as_str()).collect();
    assert_eq!(names, ["iPhone 17 Pro", "iPad Air 11-inch (M4)"]);
    assert_eq!(catalog.runtimes[0].name, "iOS 27.2");

    let create = |name, model, version| simulators.create_simulator(name, model, version, false);
    let tablet = create("My iPad", "ipad air 11-inch (m4)", Some("26.3"));
    let tablet = tablet.await.unwrap();
    assert_eq!(tablet.name, "My iPad");
    assert_eq!(tablet.platform, DevicePlatform::IpadOs);
    assert_eq!(tablet.os_version, "26.3");
    assert_eq!(tablet.state, DeviceState::Shutdown);
    let twice = create("My iPad", "iPhone 17 Pro", None).await.unwrap_err();
    assert!(twice.to_string().contains("exists"), "{twice}");
    let model = create("Other", "iPhone 3G", None).await.unwrap_err();
    assert!(model.to_string().contains("iPhone 17 Pro"), "{model}");
    let version = create("Other", "iPhone 17 Pro", Some("12.0"));
    assert!(version.await.unwrap_err().to_string().contains("iOS 26.3"));

    simulators.rename_device(WORK, "Play").await.unwrap();
    let devices = simulators.devices(false).await.unwrap();
    assert_eq!(
        (devices[0].id.as_str(), devices[0].name.as_str()),
        (WORK, "Play")
    );
    let copy = simulators.clone_simulator(WORK, "Second").await.unwrap();
    assert_ne!(copy.id, WORK);
    simulators.erase_simulator(WORK).await.unwrap();

    simulators.boot(WORK).await.unwrap();
    let running = simulators.erase_simulator(WORK).await.unwrap_err();
    assert_eq!(running.to_string(), "Shut down Play first.");
    assert!(simulators.delete_device(WORK).await.is_err());
    assert!(simulators.clone_simulator(WORK, "Third").await.is_err());
    simulators.shutdown(WORK).await.unwrap();
    simulators.delete_device(WORK).await.unwrap();
    let left = simulators.devices(false).await.unwrap();
    assert!(left.iter().all(|device| device.id != WORK));
    let gone = simulators.delete_device(WORK).await;
    assert_eq!(gone, Err(DeviceError::DeviceNotFound(WORK.into())));
    // A Fleet worker's phone is none of these.
    let worker = "device-a64-tethertest-0123456789abc";
    assert!(simulators.delete_device(worker).await.is_err());

    fs::write(root.path().join("no-runtimes"), "").unwrap();
    let catalog = simulators.simulator_catalog().await.unwrap();
    assert!(catalog.models.is_empty());
    assert_eq!(catalog.unavailable[0].platform, DevicePlatform::Ios);
}

#[tokio::test]
async fn a_recording_goes_where_it_is_told_or_into_the_movies() {
    let (root, simulators) = setup();
    simulators.boot(WORK).await.unwrap();
    let movies = root.path().join("Videos/Tether");
    let recordings = Recordings::new(Arc::new(simulators), movies.clone());
    assert_eq!(recordings.recording_status(WORK).await, Ok(false));
    assert!(recordings.stop_recording(WORK).await.is_err());
    let started = recordings.start_recording(WORK, None).await.unwrap();
    let path = PathBuf::from(&started.path);
    assert_eq!(path.parent(), Some(movies.as_path()));
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("Work 2") && name.ends_with(".mp4"),
        "{name}"
    );
    assert_eq!(recordings.recording_status(WORK).await, Ok(true));
    let twice = recordings.start_recording(WORK, None).await.unwrap_err();
    assert!(twice.contains("stop it first"), "{twice}");
    assert_eq!(recordings.stop_recording(WORK).await, Ok(path));
    let named = root.path().join("new/demo.mp4");
    let started = recordings.start_recording(WORK, Some(named.clone()));
    assert_eq!(PathBuf::from(started.await.unwrap().path), named);
    assert_eq!(recordings.stop_recording(WORK).await, Ok(named));
}
