//! Managing Android emulators from the agent tools: `boot_device` with `cold_boot`,
//! `wipe_emulator_data`, `edit_emulator` and `duplicate_emulator`, on a fake backend that only
//! records what it was asked, and the last two from a paired browser.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::ToolFailure;
use tether_core::tools::catalog::{Tool, parse_allow};
use tether_core::tools::remote::{REMOTE_HOST_TOOLS, REMOTE_TOOLS, remote_tool};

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

/// A stopped and a running Android emulator, and a stopped simulator.
fn setup(script: Vec<Option<tether_core::host::ApprovalDecision>>) -> Harness {
    use DeviceKind::{Emulator, Simulator};
    use DevicePlatform::{Android, Ios};
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            device("EMU", Emulator, Android, DeviceState::Shutdown),
            device("RUNNING", Emulator, Android, DeviceState::Booted),
            device("SIM", Simulator, Ios, DeviceState::Shutdown),
        ],
    ));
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

// MARK: Cold boot

#[test]
fn boot_device_offers_cold_boot_and_says_what_it_is_for() {
    let schema = Tool::BootDevice.input_schema();
    assert_eq!(schema["properties"]["cold_boot"]["type"], "boolean");
    assert_eq!(schema["required"], json!(["device"]));
    assert!(Tool::BootDevice.description().contains("cold_boot"));
    assert!(!Tool::BootDevice.needs_approval());
}

#[tokio::test]
async fn cold_boot_starts_a_stopped_emulator_without_its_saved_state() {
    let h = setup(vec![]);
    let text = h
        .text("boot_device", json!({"device": "EMU", "cold_boot": true}))
        .await;
    assert_eq!(text, "Booted Test EMU cold, without its saved state.");
    assert_eq!(h.backend.cold_booted(), ["EMU"]);
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Cold boot Test EMU"
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_plain_boot_is_not_cold() {
    let h = setup(vec![]);
    for arguments in [
        json!({"device": "EMU"}),
        json!({"device": "SIM", "cold_boot": false}),
    ] {
        h.text("boot_device", arguments).await;
    }
    assert!(h.backend.cold_booted().is_empty());
}

#[tokio::test]
async fn cold_boot_is_refused_for_a_running_emulator_and_for_other_devices() {
    let h = setup(vec![]);
    let running = failure(
        h.call(
            "boot_device",
            json!({"device": "RUNNING", "cold_boot": true}),
        )
        .await,
    );
    assert!(running.contains("already running"), "{running}");
    assert!(running.contains("shutdown_device"), "{running}");
    let simulator = failure(
        h.call("boot_device", json!({"device": "SIM", "cold_boot": true}))
            .await,
    );
    assert!(simulator.contains("Android emulators"), "{simulator}");
    assert!(h.backend.cold_booted().is_empty());
}

#[tokio::test]
async fn cold_boot_must_be_a_boolean() {
    let h = setup(vec![]);
    match h
        .call("boot_device", json!({"device": "EMU", "cold_boot": "yes"}))
        .await
    {
        Err(ToolFailure::Invalid(message)) => assert!(message.contains("cold_boot"), "{message}"),
        other => panic!("expected invalid params, got {other:?}"),
    }
}

// MARK: Wipe data

#[test]
fn wipe_emulator_data_always_asks_and_erases_data() {
    let tool = Tool::WipeEmulatorData;
    assert_eq!(tool.name(), "wipe_emulator_data");
    assert_eq!(Tool::from_name("wipe_emulator_data"), Some(tool));
    assert!(tool.needs_approval() && tool.erases_data());
    assert_eq!(tool.annotations().destructive, Some(true));
    assert_eq!(tool.input_schema()["required"], json!(["device"]));
    for needle in [
        "approves",
        "cannot be undone",
        "shutdown_device",
        "Android emulators",
    ] {
        assert!(tool.description().contains(needle), "{needle}");
    }
    // `--allow all` never covers it.
    assert!(!parse_allow("all").unwrap().tools.contains(&tool));
}

#[test]
fn a_paired_browser_wipes_only_through_the_tool_itself() {
    // Listed, after the page's own confirmation, with no argument but the device the call names.
    for name in ["wipe_emulator_data", "erase_simulator"] {
        let wipe = remote_tool(name).unwrap();
        assert!(wipe.arguments.is_empty() && wipe.takes_device());
    }
    for remote in REMOTE_TOOLS.iter().chain(REMOTE_HOST_TOOLS.iter()) {
        // `uninstall_app` erases too, and is put to the person at the Mac instead.
        assert!(
            !remote.tool.erases_data()
                || matches!(
                    remote.tool,
                    Tool::WipeEmulatorData
                        | Tool::EraseDevice
                        | Tool::EraseSimulator
                        | Tool::UninstallApp
                        | Tool::DeleteSimulator
                        | Tool::ClearAppData
                        | Tool::ClearNotifications
                ),
            "{}",
            remote.name()
        );
        assert!(
            remote.arguments.iter().all(|a| !a.contains("wipe")),
            "{}",
            remote.name()
        );
    }
}

#[tokio::test]
async fn wiping_asks_by_name_every_time_then_wipes() {
    let h = setup(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowOnce),
    ]);
    for _ in 0..2 {
        let text = h.text("wipe_emulator_data", json!({"device": "EMU"})).await;
        assert!(
            text.starts_with("Wiped the Android emulator \"Test EMU\" (EMU)"),
            "{text}"
        );
    }
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        2,
        "allowing it for the session must not allow the next"
    );
    assert_eq!(asked[0].tool, "wipe_emulator_data");
    assert_eq!(asked[0].title, "Wipe the data of the emulator Test EMU?");
    let detail = asked[0].detail.clone().unwrap();
    assert!(
        detail.contains("Test Agent wants to wipe the Android emulator Test EMU (EMU)"),
        "{detail}"
    );
    assert!(detail.contains("cannot be undone"), "{detail}");
    assert!(asked[0].erases_data && asked[0].asked_every_time);
    assert_eq!(asked[0].device_id.as_deref(), Some("EMU"));
    assert_eq!(h.backend.wiped(), ["EMU", "EMU"]);
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Wipe emulator Test EMU"
    );
}

#[tokio::test]
async fn declining_leaves_the_emulator_alone() {
    let h = setup(vec![Some(ApprovalDecision::Deny)]);
    match h.call("wipe_emulator_data", json!({"device": "EMU"})).await {
        Err(ToolFailure::Denied(message)) => {
            assert_eq!(message, "The user declined to wipe the emulator Test EMU.")
        }
        other => panic!("expected a denial, got {other:?}"),
    }
    assert!(h.backend.wiped().is_empty());
}

#[tokio::test]
async fn a_running_emulator_or_another_device_is_refused_before_anyone_is_asked() {
    let h = setup(vec![]);
    let running = failure(
        h.call("wipe_emulator_data", json!({"device": "RUNNING"}))
            .await,
    );
    assert!(running.contains("shutdown_device"), "{running}");
    let simulator = failure(h.call("wipe_emulator_data", json!({"device": "SIM"})).await);
    assert!(simulator.contains("is a simulator"), "{simulator}");
    match h.call("wipe_emulator_data", json!({})).await {
        Err(ToolFailure::Invalid(message)) => {
            assert!(message.contains("\"device\" is required"), "{message}")
        }
        other => panic!("expected invalid params, got {other:?}"),
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(h.backend.wiped().is_empty());
}

#[tokio::test]
async fn it_cannot_run_inside_a_batch() {
    let h = setup(vec![]);
    let result = h
        .call(
            "batch",
            json!({"steps": [{"tool": "wipe_emulator_data", "arguments": {"device": "EMU"}}]}),
        )
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("cannot run inside a batch")),
        "{result:?}"
    );
    assert!(h.backend.wiped().is_empty());
}

// MARK: Edit and duplicate

async fn remote(
    h: &Harness,
    client: &tether_core::host::AgentClient,
    device: &str,
    tool: &str,
    arguments: &str,
) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    tether_core::tools::remote::RemoteTools::new(h.host.clone())
        .call(
            client.clone(),
            device,
            tool,
            arguments,
            std::time::Duration::from_secs(10),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
}

#[test]
fn editing_and_duplicating_ask_no_one_and_erase_nothing() {
    for (tool, name, required) in [
        (Tool::EditEmulator, "edit_emulator", json!(["device"])),
        (
            Tool::DuplicateEmulator,
            "duplicate_emulator",
            json!(["device", "name"]),
        ),
    ] {
        assert_eq!(tool.name(), name);
        assert_eq!(Tool::from_name(name), Some(tool));
        assert!(!tool.needs_approval() && !tool.erases_data(), "{name}");
        assert_eq!(tool.annotations().destructive, Some(false), "{name}");
        assert_eq!(tool.input_schema()["required"], required, "{name}");
        assert!(tool.is_serialized(), "{name}");
        for needle in ["shutdown_device", "Android emulators"] {
            assert!(tool.description().contains(needle), "{name}: {needle}");
        }
    }
    let schema = Tool::EditEmulator.input_schema();
    assert_eq!(schema["properties"]["memory_mb"]["minimum"], 512);
    assert_eq!(schema["properties"]["memory_mb"]["maximum"], 65536);
    assert_eq!(schema["properties"]["cores"]["maximum"], 64);
    assert_eq!(
        schema["properties"]["boot"]["enum"],
        json!(["quick", "cold"])
    );
    assert!(schema["properties"].get("storage_mb").is_none());
}

#[tokio::test]
async fn edit_emulator_reports_the_settings_and_saves_only_what_changes() {
    let h = setup(vec![]);
    let read: serde_json::Value = serde_json::from_str(
        &h.text("edit_emulator", json!({"device": "EMU", "format": "json"}))
            .await,
    )
    .unwrap();
    assert!(read["host_cores"].as_u64().unwrap() >= 1, "{read}");
    let mut settings = read.clone();
    settings.as_object_mut().unwrap().remove("host_cores");
    assert_eq!(
        settings,
        json!({"name": "Test EMU", "memory_mb": 2048, "cores": 4, "storage_mb": 6144, "boot": "quick"})
    );
    assert!(
        h.backend.configuration("EMU").is_none(),
        "reading saves nothing"
    );
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Read emulator settings of Test EMU"
    );

    let text = h
        .text(
            "edit_emulator",
            json!({"device": "EMU", "name": "Renamed", "memory_mb": 4096, "cores": 2, "boot": "cold"}),
        )
        .await;
    assert!(
        text.starts_with(
            "Saved the settings of the Android emulator Test EMU (EMU) for its next start"
        ),
        "{text}"
    );
    assert_eq!(
        h.backend.configuration("EMU"),
        Some(EmulatorConfiguration {
            name: "Renamed".into(),
            memory_mb: 4096,
            cores: 2,
            storage_mb: 6144,
            boot: EmulatorBootOption::Cold,
        })
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn edit_emulator_bounds_memory_cores_and_names() {
    let h = setup(vec![]);
    for arguments in [
        json!({"device": "EMU", "memory_mb": 256}),
        json!({"device": "EMU", "memory_mb": 70000}),
        json!({"device": "EMU", "memory_mb": 2048.5}),
        json!({"device": "EMU", "cores": 0}),
        json!({"device": "EMU", "cores": 65}),
        json!({"device": "EMU", "boot": "warm"}),
        json!({"device": "EMU", "name": "   "}),
        json!({"device": "EMU", "name": "two\nlines"}),
        json!({"device": "EMU", "name": "x".repeat(129)}),
        json!({"device": "EMU", "storage_mb": 8192}),
    ] {
        let result = h.call("edit_emulator", arguments.clone()).await;
        assert!(
            matches!(&result, Err(ToolFailure::Invalid(_))),
            "{arguments}: {result:?}"
        );
    }
    assert!(h.backend.configuration("EMU").is_none());
}

#[tokio::test]
async fn editing_or_duplicating_a_running_emulator_or_another_device_is_refused() {
    let h = setup(vec![]);
    for tool in ["edit_emulator", "duplicate_emulator"] {
        let running = failure(
            h.call(
                tool,
                json!({"device": "RUNNING", "name": "Copy", "cores": 2}),
            )
            .await,
        );
        assert!(running.contains("shutdown_device"), "{running}");
        let simulator = failure(
            h.call(tool, json!({"device": "SIM", "name": "Copy", "cores": 2}))
                .await,
        );
        assert!(simulator.contains("is a simulator"), "{simulator}");
    }
    assert!(h.backend.configuration("RUNNING").is_none());
    assert_eq!(h.host.registry.devices(false).await.len(), 3);
}

#[tokio::test]
async fn duplicate_emulator_copies_under_a_new_name_and_never_over_another() {
    let h = setup(vec![]);
    let text = h
        .text(
            "duplicate_emulator",
            json!({"device": "EMU", "name": "Test Copy"}),
        )
        .await;
    assert_eq!(
        text,
        "Duplicated the Android emulator \"Test EMU\" as \"Test Copy\", id Test_Copy. It is shut down; boot_device starts it, with a cold boot the first time."
    );
    assert_eq!(
        tether_core::tools::simulators::created_simulator_id(&text),
        Some("Test_Copy")
    );
    let copy = h.host.registry.resolve(Some("Test_Copy")).await.unwrap();
    assert_eq!(copy.state, DeviceState::Shutdown);
    let taken = h
        .call(
            "duplicate_emulator",
            json!({"device": "EMU", "name": "test copy"}),
        )
        .await;
    assert!(
        matches!(&taken, Err(ToolFailure::Failed(m)) if m.contains("already exists")),
        "{taken:?}"
    );
    assert!(matches!(
        h.call("duplicate_emulator", json!({"device": "EMU"})).await,
        Err(ToolFailure::Invalid(_))
    ));
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn neither_runs_inside_a_batch() {
    let h = setup(vec![]);
    for tool in ["edit_emulator", "duplicate_emulator"] {
        let result = h
            .call(
                "batch",
                json!({"steps": [{"tool": tool, "arguments": {"name": "Copy", "cores": 2}}]}),
            )
            .await;
        assert!(
            matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("cannot run inside a batch")),
            "{result:?}"
        );
    }
}

// MARK: From a browser

#[test]
fn a_browser_passes_exactly_these_arguments() {
    let edit = remote_tool("edit_emulator").unwrap();
    assert_eq!(
        edit.arguments,
        ["name", "memory_mb", "cores", "boot", "format"]
    );
    assert!(edit.takes_device());
    let duplicate = remote_tool("duplicate_emulator").unwrap();
    assert_eq!(duplicate.arguments, ["name"]);
    assert!(duplicate.takes_device());
    for spec in [edit, duplicate] {
        assert!(!spec.tool.erases_data() && !spec.tool.needs_approval());
        for never in [
            "device",
            "storage_mb",
            "storage",
            "path",
            "wipe_data",
            "force",
            "overwrite",
        ] {
            assert!(!spec.arguments.contains(&never), "{}: {never}", spec.name());
        }
    }
}

#[tokio::test]
async fn a_browser_edits_a_stopped_emulator_within_the_same_bounds() {
    use tether_core::tools::remote::remote_arguments;
    let h = setup(vec![]);
    let me = tether_core::host::AgentClient::new("Test Browser");
    let json = remote(&h, &me, "EMU", "edit_emulator", r#"{"format":"json"}"#)
        .await
        .unwrap()
        .joined_text();
    assert!(json.contains(r#""memory_mb":2048"#), "{json}");
    remote(
        &h,
        &me,
        "EMU",
        "edit_emulator",
        r#"{"memory_mb":3072,"cores":2,"boot":"cold","name":"From Browser"}"#,
    )
    .await
    .unwrap();
    let saved = h.backend.configuration("EMU").unwrap();
    assert_eq!(
        (saved.memory_mb, saved.cores, saved.name.as_str()),
        (3072, 2, "From Browser")
    );

    for (arguments, expected) in [
        (r#"{"storage_mb":8192}"#, "cannot pass \"storage_mb\""),
        (r#"{"device":"RUNNING"}"#, "cannot pass \"device\""),
        (
            r#"{"name":"Bad\u202ename"}"#,
            "edit_emulator: A simulator name",
        ),
        (r#"{"name":"  spaced"}"#, "edit_emulator: A simulator name"),
    ] {
        let error = remote_arguments("edit_emulator", "EMU", arguments).unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Invalid(m) if m.contains(expected)),
            "{arguments}: {error:?}"
        );
    }
    // Memory and cores outside the bounds are refused by the tool's own parsing.
    for arguments in [r#"{"memory_mb":100000}"#, r#"{"cores":1000}"#] {
        let result = remote(&h, &me, "EMU", "edit_emulator", arguments).await;
        assert!(
            matches!(&result, Err(ToolFailure::Invalid(_))),
            "{arguments}: {result:?}"
        );
    }
    assert!(matches!(
        remote(&h, &me, "", "edit_emulator", "{}").await,
        Err(ToolFailure::Invalid(m)) if m.contains("no device given")
    ));
}

#[tokio::test]
async fn a_browser_duplicate_counts_against_its_simulator_limit() {
    use tether_core::tools::remote::{MAX_REMOTE_SIMULATORS, remote_arguments};
    let h = setup(vec![]);
    let me = tether_core::host::AgentClient::new("Test Browser");
    for index in 0..MAX_REMOTE_SIMULATORS {
        let arguments = format!(r#"{{"name":"Copy {index}"}}"#);
        remote(&h, &me, "EMU", "duplicate_emulator", &arguments)
            .await
            .unwrap();
    }
    assert_eq!(
        h.host.remote_simulators.count(&me.id),
        MAX_REMOTE_SIMULATORS
    );
    let error = remote(
        &h,
        &me,
        "EMU",
        "duplicate_emulator",
        r#"{"name":"One More"}"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, ToolFailure::Failed(m) if m.contains("the most it may")),
        "{error:?}"
    );
    let error =
        remote_arguments("duplicate_emulator", "EMU", r#"{"name":"Rocket\u0000"}"#).unwrap_err();
    assert!(matches!(&error, ToolFailure::Invalid(m) if m.starts_with("duplicate_emulator: ")));
    let error = remote_arguments(
        "duplicate_emulator",
        "EMU",
        r#"{"name":"Copy","path":"/tmp"}"#,
    )
    .unwrap_err();
    assert!(matches!(&error, ToolFailure::Invalid(m) if m.contains("cannot pass")));
}
