//! The emulator snapshot tools, on a fake backend: listing and saving ask no one, loading and
//! deleting ask the person every time by name, and anything but a running Android emulator is
//! refused before anyone is asked.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::model::*;
use tether_core::snapshot::{EmulatorSnapshot, SnapshotStatus};
use tether_core::testing::{FakeBackend, FakeEvent};
use tether_core::tools::ToolFailure;
use tether_core::tools::catalog::{Tool, parse_allow};

fn device(
    id: &str,
    kind: DeviceKind,
    platform: DevicePlatform,
    state: DeviceState,
) -> DeviceDescriptor {
    DeviceDescriptor {
        id: id.into(),
        name: format!("Test {id}"),
        kind,
        platform,
        os_version: "15".into(),
        model_name: "Model".into(),
        model_identifier: None,
        state,
        backend_id: "fake".into(),
        unavailability_reason: None,
        simulator: Default::default(),
    }
}

fn snapshot(name: &str, status: SnapshotStatus) -> EmulatorSnapshot {
    EmulatorSnapshot {
        id: name.replace(' ', "_"),
        name: name.into(),
        created_at: Some(1_765_000_000),
        size_bytes: Some(2_090_000_000),
        status,
    }
}

/// A running emulator with one snapshot, a stopped emulator and a booted simulator.
fn setup(script: Vec<Option<ApprovalDecision>>) -> Harness {
    use DeviceKind::{Emulator, Simulator};
    use DevicePlatform::{Android, Ios};
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            device("EMU", Emulator, Android, DeviceState::Booted),
            device("STOPPED", Emulator, Android, DeviceState::Shutdown),
            device("SIM", Simulator, Ios, DeviceState::Booted),
        ],
    ));
    backend
        .fake_session("EMU")
        .unwrap()
        .set_snapshots(Some(vec![snapshot("Logged in", SnapshotStatus::Loaded)]));
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let (host, home) = host(approvals.clone(), feed.clone(), backend.clone());
    let host = Arc::new(host);
    let session = tether_core::tools::ToolSession::new(
        host.clone(),
        tether_core::host::AgentClient::new("Test Agent"),
    );
    Harness {
        backend,
        approvals,
        feed,
        host,
        session,
        home,
    }
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn names(h: &Harness) -> Vec<String> {
    h.backend
        .fake_session("EMU")
        .unwrap()
        .snapshots()
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

fn snapshot_events(h: &Harness) -> Vec<FakeEvent> {
    h.backend
        .fake_session("EMU")
        .unwrap()
        .events()
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                FakeEvent::SnapshotSaved(_)
                    | FakeEvent::SnapshotLoaded(_)
                    | FakeEvent::SnapshotDeleted(_)
            )
        })
        .collect()
}

#[test]
fn listing_and_saving_ask_no_one_and_loading_and_deleting_ask_every_time() {
    let list = Tool::from_name("list_emulator_snapshots").unwrap();
    let save = Tool::from_name("save_emulator_snapshot").unwrap();
    let load = Tool::from_name("load_emulator_snapshot").unwrap();
    let delete = Tool::from_name("delete_emulator_snapshot").unwrap();
    assert!(list.annotations().read_only && !list.needs_approval());
    assert!(!save.needs_approval() && !save.erases_data());
    assert_eq!(save.annotations().destructive, Some(false));
    assert_eq!(save.annotations().idempotent, Some(false));
    for tool in [load, delete] {
        assert!(tool.needs_approval() && tool.erases_data(), "{tool:?}");
        assert_eq!(tool.annotations().destructive, Some(true));
        assert!(tool.description().contains("approves"));
        assert!(!parse_allow("all").unwrap().tools.contains(&tool));
        assert_eq!(tool.input_schema()["required"], json!(["name"]));
    }
    assert_eq!(save.input_schema()["required"], json!(["name"]));
}

#[tokio::test]
async fn list_shows_each_snapshot_as_text_or_json() {
    let h = setup(vec![]);
    let text = h
        .text("list_emulator_snapshots", json!({"device": "EMU"}))
        .await;
    assert_eq!(
        text,
        "Test EMU has 1 snapshot, newest first:\n- Logged in (id Logged_in): saved 2025-12-06 05:46 UTC, 2.1 GB, loaded"
    );
    let json_text = h
        .text(
            "list_emulator_snapshots",
            json!({"device": "EMU", "format": "json"}),
        )
        .await;
    let value: serde_json::Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(
        value,
        json!({"snapshots": [{"id": "Logged_in", "name": "Logged in", "created_at": 1_765_000_000, "size_bytes": 2_090_000_000u64, "status": "loaded"}]})
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn saving_adds_a_snapshot_without_asking_and_refuses_bad_names() {
    let h = setup(vec![]);
    let text = h
        .text(
            "save_emulator_snapshot",
            json!({"device": "EMU", "name": "  Before change "}),
        )
        .await;
    assert_eq!(
        text,
        "Saved the state of Test EMU as the snapshot “Before change” (id Before_change, 2.0 GB). load_emulator_snapshot puts it back."
    );
    assert_eq!(names(&h), ["Before change", "Logged in"]);
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Save snapshot Before change"
    );
    for bad in ["", "a/b", "default_boot", ".x", "two  spaces"] {
        match h
            .call(
                "save_emulator_snapshot",
                json!({"device": "EMU", "name": bad}),
            )
            .await
        {
            Err(ToolFailure::Invalid(message)) => {
                assert!(message.starts_with("save_emulator_snapshot:"), "{message}")
            }
            other => panic!("{bad:?}: expected invalid params, got {other:?}"),
        }
    }
    // A taken name, in any case, is refused by the device, not replaced.
    let taken = failure(
        h.call(
            "save_emulator_snapshot",
            json!({"device": "EMU", "name": "logged IN"}),
        )
        .await,
    );
    assert!(taken.contains("already has a snapshot"), "{taken}");
    assert_eq!(names(&h), ["Before change", "Logged in"]);
}

#[tokio::test]
async fn loading_asks_by_name_every_time_then_loads() {
    let h = setup(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowOnce),
    ]);
    for _ in 0..2 {
        let text = h
            .text(
                "load_emulator_snapshot",
                json!({"device": "EMU", "name": "Logged in"}),
            )
            .await;
        assert!(
            text.starts_with("Loaded the snapshot “Logged in” on Test EMU"),
            "{text}"
        );
    }
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        2,
        "allowing it for the session must not allow the next"
    );
    assert_eq!(asked[0].tool, "load_emulator_snapshot");
    assert_eq!(asked[0].title, "Load the snapshot “Logged in” on Test EMU?");
    let detail = asked[0].detail.clone().unwrap();
    assert!(detail.starts_with("Test Agent wants to put the Android emulator Test EMU back in the state of its snapshot “Logged in”."), "{detail}");
    assert!(detail.contains("discarded"), "{detail}");
    assert!(asked[0].erases_data && asked[0].asked_every_time);
    assert_eq!(asked[0].device_id.as_deref(), Some("EMU"));
    assert_eq!(
        snapshot_events(&h),
        [
            FakeEvent::SnapshotLoaded("Logged in".into()),
            FakeEvent::SnapshotLoaded("Logged in".into())
        ]
    );
}

#[tokio::test]
async fn deleting_asks_by_name_and_declining_keeps_the_snapshot() {
    let h = setup(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
    ]);
    match h
        .call(
            "delete_emulator_snapshot",
            json!({"device": "EMU", "name": "Logged in"}),
        )
        .await
    {
        Err(ToolFailure::Denied(message)) => assert_eq!(
            message,
            "The user declined to delete the snapshot “Logged in” of Test EMU."
        ),
        other => panic!("expected a denial, got {other:?}"),
    }
    assert_eq!(names(&h), ["Logged in"]);
    let text = h
        .text(
            "delete_emulator_snapshot",
            json!({"device": "EMU", "name": "Logged_in"}),
        )
        .await;
    assert_eq!(text, "Deleted the snapshot “Logged_in” of Test EMU.");
    assert!(names(&h).is_empty());
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked[1].title,
        "Delete the snapshot “Logged_in” of Test EMU?"
    );
    assert!(
        asked[1]
            .detail
            .as_deref()
            .unwrap()
            .contains("cannot be undone"),
        "{:?}",
        asked[1].detail
    );
}

#[tokio::test]
async fn anything_but_a_running_emulator_is_refused_before_anyone_is_asked() {
    let h = setup(vec![]);
    for tool in [
        "list_emulator_snapshots",
        "save_emulator_snapshot",
        "load_emulator_snapshot",
        "delete_emulator_snapshot",
    ] {
        let stopped = failure(
            h.call(tool, json!({"device": "STOPPED", "name": "Logged in"}))
                .await,
        );
        assert!(stopped.contains("boot_device"), "{tool}: {stopped}");
        let simulator = failure(
            h.call(tool, json!({"device": "SIM", "name": "Logged in"}))
                .await,
        );
        assert_eq!(
            simulator, "Only Android emulators have snapshots, and Test SIM is a simulator.",
            "{tool}"
        );
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(snapshot_events(&h).is_empty());
}

#[tokio::test]
async fn a_missing_snapshot_is_said_plainly() {
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let missing = failure(
        h.call(
            "load_emulator_snapshot",
            json!({"device": "EMU", "name": "Nope"}),
        )
        .await,
    );
    assert!(missing.contains("no snapshot named “Nope”"), "{missing}");
}

#[tokio::test]
async fn loading_and_deleting_cannot_run_inside_a_batch() {
    let h = setup(vec![]);
    for tool in ["load_emulator_snapshot", "delete_emulator_snapshot"] {
        let result = h
            .call(
                "batch",
                json!({"device": "EMU", "steps": [{"tool": tool, "arguments": {"name": "Logged in"}}]}),
            )
            .await;
        assert!(
            matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("cannot run inside a batch")),
            "{tool}: {result:?}"
        );
    }
    assert!(snapshot_events(&h).is_empty());
    assert_eq!(names(&h), ["Logged in"]);
}

#[tokio::test(start_paused = true)]
async fn saving_a_snapshot_checks_the_original_hold_after_opening_the_session() {
    use async_trait::async_trait;
    use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
    use tether_core::device_holds::{DeviceHolds, fake::FakeDeviceHolds};
    use tether_core::testing::FakeSession;
    struct Opening(Arc<FakeSession>, Arc<FakeDeviceHolds>, bool);
    #[async_trait]
    impl DeviceBackend for Opening {
        async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
            Ok(vec![self.0.device()])
        }
        async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
            tokio::task::yield_now().await;
            if self.2 {
                assert!(self.1.release(id).await);
                self.1.agent_call(id).await.unwrap();
            }
            Ok(self.0.clone())
        }
    }
    for replaced in [false, true] {
        let holds = Arc::new(FakeDeviceHolds::default());
        let phone = Arc::new(FakeSession::new(device(
            "EMU",
            DeviceKind::Emulator,
            DevicePlatform::Android,
            DeviceState::Booted,
        )));
        phone.set_snapshots(Some(Vec::new()));
        let h = Harness::with(vec![], |host| {
            host.registry = DeviceRegistry::new(vec![Arc::new(Opening(
                phone.clone(),
                holds.clone(),
                replaced,
            ))]);
            host.holds = Some(holds.clone());
        });
        h.session.keep_to_device_holds();
        let out = h
            .call(
                "save_emulator_snapshot",
                json!({"device":"EMU","name":"Before"}),
            )
            .await;
        assert_eq!(
            phone.snapshots().unwrap().len(),
            usize::from(!replaced),
            "{out:?}"
        );
        if replaced {
            assert!(out.unwrap_err().to_string().contains("ended"));
        } else {
            assert!(!out.unwrap().is_error);
        }
    }
}
