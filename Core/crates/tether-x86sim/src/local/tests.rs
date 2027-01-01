use std::fs;
use std::os::unix::fs::symlink;

use tether_core::model::{HardwareButton, HidKey, KeyModifiers, Keystroke, Point};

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
    let again = simulators.open_session(WORK).await.unwrap();
    assert_eq!(
        again.ui_tree().await.unwrap().children[0].label.as_deref(),
        Some("Done")
    );
    let log = events(&root);
    assert_eq!(log.matches("\"tap\"").count(), 1);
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
    let registered = simulators.device_registration(WORK).await.unwrap().unwrap();
    assert!(!events(&root).contains("screenshot"));
    let old = simulators
        .open_registered_session(WORK, &registered)
        .await
        .unwrap();
    let folder = root.path().join(WORK);
    fs::rename(&folder, root.path().join("moved")).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("running"), "").unwrap();
    assert_eq!(
        old.tap(Point::new(40., 100.)).await,
        Err(DeviceError::Cancelled)
    );
    assert!(
        simulators
            .open_registered_session(WORK, &registered)
            .await
            .is_err()
    );
    let next = simulators.device_registration(WORK).await.unwrap().unwrap();
    assert_ne!(registered, next);
    assert!(
        simulators
            .open_registered_session(WORK, &registered)
            .await
            .is_err()
    );
    let new = simulators
        .open_registered_session(WORK, &next)
        .await
        .unwrap();
    new.tap(Point::new(40., 100.)).await.unwrap();
    assert_eq!(events(&root).matches("\"tap\"").count(), 1);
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

#[tokio::test]
async fn keys_buttons_and_a_leading_dash_reach_the_launcher_as_commands_it_knows() {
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
    session
        .press_button(HardwareButton::VolumeUp)
        .await
        .unwrap();
    assert!(session.press_button(HardwareButton::Action).await.is_err());
    session.type_text("-5 °C").await.unwrap();
    let log = events(&root);
    let sent: Vec<Vec<String>> = log
        .lines()
        .map(|line| serde_json::from_str::<Vec<String>>(line).unwrap())
        .filter(|line| line[0] == "--phone")
        .map(|line| line[2..].to_vec())
        .collect();
    let last: Vec<String> = sent[sent.len() - 5..]
        .iter()
        .map(|line| line.join(" "))
        .collect();
    assert_eq!(
        last,
        [
            "key shift+cmd+0x04 --after none",
            "home",
            "button volup",
            "key 0x2d --after none",
            "type 5 °C --after none",
        ]
    );
}

#[tokio::test]
async fn starting_a_selected_folder_preserves_the_identity_but_replacing_it_never_does() {
    let (root, simulators) = setup();
    let first = simulators.device_registration(WORK).await.unwrap().unwrap();
    tether_core::device::with_registration(WORK, &first, simulators.boot(WORK))
        .await
        .unwrap();
    let session = simulators
        .open_registered_session(WORK, &first)
        .await
        .unwrap();
    assert!(session.device().is_booted());
    simulators.shutdown(WORK).await.unwrap();
    let stopped = simulators.device_registration(WORK).await.unwrap().unwrap();
    assert_ne!(first, stopped);
    let folder = root.path().join(WORK);
    fs::rename(&folder, root.path().join("retired")).unwrap();
    fs::create_dir(&folder).unwrap();
    assert!(
        tether_core::device::with_registration(WORK, &stopped, simulators.boot(WORK))
            .await
            .is_err()
    );
    assert!(!folder.join("running").exists());
    assert_eq!(events(&root).matches("\"start\"").count(), 1);
}
