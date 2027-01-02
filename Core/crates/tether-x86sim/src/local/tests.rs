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

mod lifecycle {
    use super::*;
    use serde_json::json;
    use tether_core::device::{DeviceRegistry, with_registration};
    use tether_core::host::{
        AgentClient, ApprovalDecision, ApprovalProvider, ApprovalRequest, FixedApprovals,
        NoObserver,
    };
    use tether_core::tools::{ToolHost, ToolSession};
    use tokio::sync::Notify;

    #[derive(Default)]
    struct Question {
        asked: Notify,
        release: Notify,
    }

    #[async_trait]
    impl ApprovalProvider for Question {
        async fn decide(&self, question: ApprovalRequest) -> ApprovalDecision {
            assert_eq!(question.device_id.as_deref(), Some(WORK));
            self.asked.notify_one();
            self.release.notified().await;
            ApprovalDecision::Deny
        }
    }

    fn host(
        simulators: Arc<LocalSimulators>,
        approval: Arc<dyn ApprovalProvider>,
    ) -> Arc<ToolHost> {
        Arc::new(ToolHost::new(
            DeviceRegistry::new(vec![simulators]),
            approval,
            Arc::new(NoObserver),
        ))
    }

    async fn queued(tool: &str, replace: bool) {
        let (root, simulators) = setup();
        let folder = root.path().join(WORK);
        let pending = Arc::new(Question::default());
        let simulators = Arc::new(simulators);
        simulators.devices(true).await.unwrap();
        if tool != "boot_device" {
            simulators.boot(WORK).await.unwrap();
        }
        let host = host(simulators.clone(), pending.clone());
        let first = ToolSession::new(host.clone(), AgentClient::new("Batch"));
        let second = ToolSession::new(host, AgentClient::new("Queued"));
        let batch_args = json!({"device":WORK,"steps":[
            {"tool":"uninstall_app","arguments":{"bundle_id":"com.example.Fixture"}}
        ]});
        let batch = first.call("batch", batch_args.as_object().unwrap());
        tokio::pin!(batch);
        tokio::select! {
            result = &mut batch => panic!("expected the batch to ask first: {result:?}"),
            _ = pending.asked.notified() => {}
        }
        // A warm inventory lets the second call reach the held turn in one poll.
        simulators.devices(true).await.unwrap();
        let args = if tool == "tap" {
            json!({"device":WORK,"x":40,"y":100})
        } else {
            json!({"device":WORK})
        };
        let call = second.call(tool, args.as_object().unwrap());
        tokio::pin!(call);
        tokio::select! {
            biased;
            result = &mut call => panic!("{tool} ran ahead of the batch: {result:?}"),
            _ = std::future::ready(()) => {}
        }
        let already = events(&root).len();
        if replace {
            fs::rename(&folder, root.path().join("retired")).unwrap();
            fs::create_dir(&folder).unwrap();
            if tool != "boot_device" {
                fs::write(folder.join("running"), "").unwrap();
            }
        }
        pending.release.notify_one();
        assert!(!batch.await.is_ok_and(|out| !out.is_error));
        let result = call.await;
        let log = events(&root);
        let later = &log[already..];
        if replace {
            assert!(
                !later.contains("\"--phone\""),
                "{tool} reached the replacement"
            );
            assert!(!result.is_ok_and(|out| !out.is_error), "{tool}");
        } else {
            assert!(result.is_ok_and(|out| !out.is_error), "{tool}");
            for action in ["start", "stop", "wait", "tap"] {
                let expected = match action {
                    "start" | "wait" => matches!(tool, "boot_device" | "restart_device"),
                    "stop" => matches!(tool, "shutdown_device" | "restart_device"),
                    _ => tool == "tap",
                };
                assert_eq!(
                    later.matches(&format!("\"{action}\"")).count(),
                    usize::from(expected),
                    "{tool} {action}"
                );
            }
        }
    }

    #[tokio::test]
    async fn direct_boot_waits_for_the_original_registration() {
        for replace in [false, true] {
            queued("boot_device", replace).await;
        }
    }
    #[tokio::test]
    async fn direct_shutdown_waits_for_the_original_registration() {
        for replace in [false, true] {
            queued("shutdown_device", replace).await;
        }
    }
    #[tokio::test]
    async fn direct_restart_waits_for_the_original_registration() {
        for replace in [false, true] {
            queued("restart_device", replace).await;
        }
    }
    #[tokio::test]
    async fn direct_input_waits_for_the_original_registration() {
        for replace in [false, true] {
            queued("tap", replace).await;
        }
    }

    #[tokio::test]
    async fn listing_during_startup_preserves_only_the_original_folder() {
        for replace in [false, true] {
            let (root, simulators) = setup();
            let token = simulators.device_registration(WORK).await.unwrap().unwrap();
            // While boot waits for home, it holds this very reference.
            let starting = simulators
                .registered(WORK, Some(&token), false)
                .await
                .unwrap();
            starting.phone(&["start"], 10).await.unwrap();
            let folder = root.path().join(WORK);
            if replace {
                fs::rename(&folder, root.path().join("retired")).unwrap();
                fs::create_dir(&folder).unwrap();
                fs::write(folder.join("running"), "").unwrap();
            }
            simulators.devices(true).await.unwrap();
            drop(starting);
            let opened = simulators.open_registered_session(WORK, &token).await;
            assert_eq!(opened.is_ok(), !replace);
            if let Ok(session) = opened {
                assert!(session.device().is_booted());
                session.tap(Point::new(40., 100.)).await.unwrap();
            }
            assert_eq!(folder.join("tapped").exists(), !replace);
        }
    }

    async fn cycle(tool: &str, replace: bool) {
        let (root, simulators) = setup();
        let simulators = Arc::new(simulators);
        simulators.boot(WORK).await.unwrap();
        let before = simulators.device_registration(WORK).await.unwrap().unwrap();
        let host = host(
            simulators.clone(),
            Arc::new(FixedApprovals(ApprovalDecision::AllowOnce)),
        );
        let caller = ToolSession::new(host, AgentClient::new("Test"));
        let args = json!({"device": WORK});
        if replace {
            fs::write(root.path().join("replace-on-stop"), "").unwrap();
        }
        let offset = events(&root).len();
        let result =
            with_registration(WORK, &before, caller.call(tool, args.as_object().unwrap())).await;
        let log = events(&root);
        let later = &log[offset..];
        assert_eq!(later.matches("\"stop\"").count(), 1);
        assert_eq!(later.matches("\"start\"").count(), usize::from(!replace));
        assert_eq!(later.matches("\"wait\"").count(), usize::from(!replace));
        assert_eq!(root.path().join(WORK).join("running").exists(), !replace);
        assert_eq!(
            result.is_ok_and(|r| !r.is_error),
            !replace && tool == "restart_device"
        );
        assert!(
            simulators
                .open_registered_session(WORK, &before)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_restart_can_boot_the_device_it_stopped_but_no_other() {
        for replace in [false, true] {
            cycle("restart_device", replace).await;
        }
    }

    #[tokio::test]
    async fn a_failed_erase_restores_only_the_device_it_stopped() {
        for replace in [false, true] {
            cycle("erase_device", replace).await;
        }
    }
}
