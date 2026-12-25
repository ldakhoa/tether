//! One person per device, as agents meet it: an agent connection's calls on a device ask the
//! host's device sessions first, `release_device` gives a device back, and a session that does not
//! keep to them (a paired browser's) is never asked. Against a fake, and once over the socket.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::device_holds::{DeviceHolds as _, LeftRunning};
use tether_core::model::{DeviceKind, DevicePlatform, DeviceState};
use tether_core::network::NetworkHost as _;
use tether_core::server::AgentServer;
use tether_core::settings::{DeviceSetting, DeviceSettingsState, SettingKey};
use tether_core::testing::{FakeEvent, sample_devices};
use tether_core::tools::{Tool, ToolFailure};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

fn agent(holds: &Arc<FakeDeviceHolds>) -> Harness {
    let holds = holds.clone();
    let h = Harness::with(vec![], move |t| t.holds = Some(holds));
    h.session.keep_to_device_holds();
    h
}

#[tokio::test]
async fn a_pinned_session_never_falls_back_to_names_hardware_or_another_owner() {
    let host = Harness::new(vec![]);
    let lease = Arc::new(FakeDeviceHolds::default());
    let scope = |id: &str| {
        tether_core::tools::ToolSession::new(
            host.host.clone(),
            tether_core::host::AgentClient::new("Fleet agent"),
        )
        .pin_virtual_device(id.to_owned(), lease.clone())
    };
    for id in ["Fake iPhone", "FAKE-PHONE", "fake-iphone", "unknown"] {
        let args = json!({"device":id});
        assert!(matches!(
            scope(id)
                .call("screenshot", args.as_object().unwrap())
                .await,
            Err(ToolFailure::Denied(_))
        ));
    }
    let id = "FAKE-IPHONE";
    let session = scope(id);
    let pinned = json!({"device":id});
    for (tool, args) in [
        ("screenshot", json!({})),
        ("screenshot", json!({"device":"FAKE-IPAD"})),
        ("release_device", pinned.clone()),
        (
            "install_app",
            json!({"device":id,"path":"/tmp/unstaged.ipa"}),
        ),
        ("erase_device", pinned.clone()),
        ("restart_device", pinned.clone()),
        ("list_devices", json!({})),
    ] {
        assert!(matches!(
            session.call(tool, args.as_object().unwrap()).await,
            Err(ToolFailure::Denied(_))
        ));
    }
    assert!(lease.calls.lock().unwrap().is_empty());
    let args = pinned.as_object().unwrap();
    assert!(session.call("screenshot", args).await.is_ok());
    lease.hold_for_person(id);
    assert!(session.call("screenshot", args).await.is_err());
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[2].id = id.to_ascii_lowercase();
    host.backend.set_devices(devices);
    assert!(matches!(
        session.call("screenshot", args).await,
        Err(ToolFailure::Denied(_))
    ));
}

fn pinned(
    host: &Harness,
    holds: &Arc<FakeDeviceHolds>,
    id: &str,
) -> tether_core::tools::ToolSession {
    tether_core::tools::ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_virtual_device(id.to_owned(), holds.clone())
}

#[tokio::test(start_paused = true)]
async fn pinned_tap_intents_stay_local_and_recheck_ownership_after_hit_testing() {
    use tether_core::device::TapDecision;
    use tether_core::model::{Rect, UiElement};

    let host = Harness::new(vec![]);
    let phone = host.phone();
    let holds = Arc::new(FakeDeviceHolds::default());
    let id = "FAKE-IPHONE";
    let session = pinned(&host, &holds, id);
    let button = UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 40.0)).label("Continue");
    let tree = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
        .children(vec![button.clone()]);
    phone.set_ui_tree(tree);
    phone.set_tap_decision(TapDecision::Choose(0));
    let ambiguous = json!({"device":id,"intent":"Proceed to the next screen"});
    let error = session
        .call("tap", ambiguous.as_object().unwrap())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("handoff:plan"));
    assert!(phone.decision_inputs().is_empty());
    assert!(phone.touches().is_empty());

    let exact = json!({"device":id,"intent":"Continue"});
    session
        .call("tap", exact.as_object().unwrap())
        .await
        .unwrap();
    assert_eq!(phone.touches().len(), 2);
    phone.set_hit_test(move |_| {
        holds.hold_for_person(id);
        Ok(Some(button.clone()))
    });
    let result = session.call("tap", exact.as_object().unwrap()).await;
    assert!(matches!(result, Err(ToolFailure::Denied(_))));
    assert_eq!(phone.touches().len(), 2);
    assert!(phone.decision_inputs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn pinned_keyboard_controls_obey_the_hold_and_native_platform_limits() {
    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let mut devices = sample_devices("fake");
    devices[1].state = DeviceState::Booted;
    let mut emulator = devices[0].clone();
    emulator.id = "FAKE-ANDROID".into();
    emulator.platform = DevicePlatform::Android;
    emulator.kind = DeviceKind::Emulator;
    devices.push(emulator);
    host.backend.set_devices(devices);

    for id in ["FAKE-IPHONE", "FAKE-IPAD", "FAKE-ANDROID"] {
        let session = pinned(&host, &holds, id);
        let device = host.backend.fake_session(id).unwrap();
        let args = json!({"device":id});
        let args = args.as_object().unwrap();
        let other = json!({"device":"FAKE-PHONE"});
        for tool in ["hide_keyboard", "toggle_keyboard"] {
            assert!(matches!(
                session.call(tool, other.as_object().unwrap()).await,
                Err(ToolFailure::Denied(_))
            ));
        }
        device.set_keyboard_up(true);
        session.call("hide_keyboard", args).await.unwrap();
        let toggle = session.call("toggle_keyboard", args).await;
        let event = if id == "FAKE-ANDROID" {
            assert!(toggle.is_err());
            FakeEvent::HideKeyboard
        } else {
            toggle.unwrap();
            FakeEvent::ToggleKeyboard
        };
        holds.hold_for_person(id);
        assert!(session.call("toggle_keyboard", args).await.is_err());
        assert!(session.call("hide_keyboard", args).await.is_err());
        assert_eq!(device.events(), [event]);
    }
    assert!(holds.starts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_the_exact_held_running_emulator_can_be_brought_online() {
    use tether_core::device::with_cancellation;
    use tokio_util::sync::CancellationToken;

    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let mut devices = sample_devices("fake");
    let mut emulator = devices[0].clone();
    emulator.id = "FAKE-ANDROID".into();
    emulator.kind = DeviceKind::Emulator;
    emulator.platform = DevicePlatform::Android;
    devices.push(emulator.clone());
    host.backend.set_devices(devices.clone());
    let phone = host.backend.fake_session(&emulator.id).unwrap();
    let offline = DeviceSettingsState {
        airplane_mode: Some(true),
        battery_level: Some(59),
        ..Default::default()
    };
    phone.set_settings(offline);
    let session = pinned(&host, &holds, &emulator.id);
    for tool in ["get_device_settings", "set_device_setting"] {
        let args = if tool == "get_device_settings" {
            json!({"device":emulator.id,"format":"json"})
        } else {
            json!({"device":emulator.id,"setting":"airplane_mode","value":false})
        };
        assert!(matches!(
            session.call(tool, args.as_object().unwrap()).await,
            Err(ToolFailure::Denied(_))
        ));
    }
    assert!(host.session.prepare_flow_network().await.is_err());
    for id in ["FAKE-PHONE", "FAKE-IPAD", "fake-android", "missing"] {
        assert!(
            pinned(&host, &holds, id)
                .prepare_flow_network()
                .await
                .is_err()
        );
    }
    pinned(&host, &holds, "FAKE-IPHONE")
        .prepare_flow_network()
        .await
        .unwrap();
    assert!(host.phone().events().is_empty());
    for change in ["physical", "platform", "backend", "shutdown", "duplicate"] {
        let mut altered = devices.clone();
        let target = altered.last_mut().unwrap();
        match change {
            "physical" => target.kind = DeviceKind::Physical,
            "platform" => target.platform = DevicePlatform::Ios,
            "backend" => target.backend_id = "replaced".into(),
            "shutdown" => target.state = DeviceState::Shutdown,
            _ => altered.push(emulator.clone()),
        }
        host.backend.set_devices(altered);
        assert!(session.prepare_flow_network().await.is_err(), "{change}");
    }
    host.backend.set_devices(devices);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        with_cancellation(cancel, session.prepare_flow_network()).await,
        Err(ToolFailure::Cancelled)
    );
    phone.set_unsupported_settings([(SettingKey::AirplaneMode, "unavailable".into())].into());
    assert!(session.prepare_flow_network().await.is_err());
    phone.set_unsupported_settings(Default::default());
    holds.hold_for_person(&emulator.id);
    assert!(session.prepare_flow_network().await.is_err());
    assert!(phone.events().is_empty());
    holds.held_by_person.lock().unwrap().clear();
    session.prepare_flow_network().await.unwrap();
    session.prepare_flow_network().await.unwrap();
    assert_eq!(
        phone.events(),
        [FakeEvent::Setting(DeviceSetting::AirplaneMode(false))]
    );
    assert_eq!(
        phone.settings_now(),
        DeviceSettingsState {
            airplane_mode: Some(false),
            ..offline
        }
    );
}

/// An emulator counts as offline only when it says so itself and no Wi-Fi is left on.
#[tokio::test(start_paused = true)]
async fn a_flow_takes_only_a_held_emulator_offline_and_reads_it_back() {
    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let mut devices = sample_devices("fake");
    let mut emulator = devices[0].clone();
    emulator.id = "FAKE-ANDROID".into();
    emulator.kind = DeviceKind::Emulator;
    emulator.platform = DevicePlatform::Android;
    devices.push(emulator.clone());
    host.backend.set_devices(devices);
    let phone = host.backend.fake_session(&emulator.id).unwrap();
    let online = DeviceSettingsState {
        airplane_mode: Some(false),
        ..Default::default()
    };
    phone.set_settings(online);
    let session = pinned(&host, &holds, &emulator.id);
    // One that cannot be set.
    phone.set_unsupported_settings([(SettingKey::AirplaneMode, "unavailable".into())].into());
    assert!(session.flow_offline(None).await.is_err());
    phone.set_unsupported_settings(Default::default());

    assert_eq!(session.flow_offline(None).await, Ok((false, false)));
    assert!(phone.events().is_empty());
    assert_eq!(session.flow_offline(Some(true)).await, Ok((true, false)));
    assert_eq!(session.flow_offline(None).await, Ok((true, true)));
    assert_eq!(session.flow_offline(Some(true)).await, Ok((true, true)));
    assert_eq!(session.flow_offline(Some(false)).await, Ok((false, true)));
    assert_eq!(
        phone.events(),
        [true, false].map(|on| FakeEvent::Setting(DeviceSetting::AirplaneMode(on)))
    );

    phone.set_settings(DeviceSettingsState {
        wifi_on_in_airplane_mode: true,
        ..online
    });
    assert!(session.flow_offline(Some(true)).await.is_err());
    phone.set_settings(online);

    let before = phone.events().len();
    holds.hold_for_person(&emulator.id);
    assert!(session.flow_offline(Some(true)).await.is_err());
    holds.held_by_person.lock().unwrap().clear();
    assert!(host.session.flow_offline(Some(true)).await.is_err());
    for id in ["FAKE-PHONE", "FAKE-IPHONE", "missing"] {
        let other = pinned(&host, &holds, id);
        assert!(other.flow_offline(Some(true)).await.is_err(), "{id}");
    }
    assert_eq!(phone.events().len(), before);
}

#[tokio::test]
async fn capture_resets_only_the_held_simulators_recent_keyboard_and_only_when_needed() {
    use tether_core::device::with_cancellation;
    use tokio_util::sync::CancellationToken;

    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let device = "FAKE-IPHONE";
    let session = pinned(&host, &holds, device);
    host.phone().set_recent_keyboard(true);
    session.prepare_flow_network().await.unwrap();
    assert!(host.session.prepare_flow_capture().await.is_err());
    for id in ["FAKE-PHONE", "FAKE-IPAD", "fake-iphone", "missing"] {
        assert!(
            pinned(&host, &holds, id)
                .prepare_flow_capture()
                .await
                .is_err()
        );
    }
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        with_cancellation(cancel, session.prepare_flow_capture()).await,
        Err(ToolFailure::Cancelled)
    );
    assert!(host.phone().events().is_empty());
    session.prepare_flow_capture().await.unwrap();
    session.prepare_flow_capture().await.unwrap();
    holds.hold_for_person(device);
    host.phone().set_recent_keyboard(true);
    assert!(session.prepare_flow_capture().await.is_err());
    assert_eq!(host.phone().events(), [FakeEvent::ResetRecentKeyboard]);
}

#[tokio::test]
async fn replay_rechecks_the_hold_before_writing_and_before_acknowledging() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tether_core::device_holds::DeviceHolds;
    use tether_core::host::AgentClient;
    use tether_core::tools::ToolSession;

    struct Expires(AtomicUsize);

    #[async_trait::async_trait]
    impl DeviceHolds for Expires {
        async fn agent_call(&self, id: &str) -> Result<(), String> {
            assert!(matches!(id, "FAKE-ANDROID" | "FAKE-IPHONE"));
            if self.0.fetch_sub(1, Ordering::Relaxed) == 0 {
                return Err("Hold ended".into());
            }
            Ok(())
        }

        async fn release(&self, _: &str) -> bool {
            panic!("network preparation must not release a hold")
        }
    }

    for renewals in [1, 2] {
        let host = Harness::new(vec![]);
        host.phone().set_recent_keyboard(true);
        let session = ToolSession::new(host.host.clone(), AgentClient::new("Fleet agent"))
            .pin_virtual_device(
                "FAKE-IPHONE".into(),
                Arc::new(Expires(AtomicUsize::new(renewals))),
            );
        assert_eq!(
            session.prepare_flow_capture().await,
            Err(ToolFailure::Denied("Hold ended".into()))
        );
        assert_eq!(host.phone().events().len(), renewals - 1);

        let host = Harness::new(vec![]);
        let mut emulator = sample_devices("fake").remove(0);
        emulator.id = "FAKE-ANDROID".into();
        emulator.kind = DeviceKind::Emulator;
        emulator.platform = DevicePlatform::Android;
        host.backend.set_devices(vec![emulator.clone()]);
        let phone = host.backend.fake_session(&emulator.id).unwrap();
        phone.set_settings(DeviceSettingsState {
            airplane_mode: Some(true),
            ..Default::default()
        });
        let session = ToolSession::new(host.host.clone(), AgentClient::new("Fleet agent"))
            .pin_virtual_device(emulator.id, Arc::new(Expires(AtomicUsize::new(renewals))));
        assert_eq!(
            session.prepare_flow_network().await,
            Err(ToolFailure::Denied("Hold ended".into()))
        );
        assert_eq!(phone.events().len(), renewals - 1);
        assert_eq!(phone.settings_now().airplane_mode, Some(renewals == 1));
    }
}

#[tokio::test]
async fn a_profile_change_restarts_only_the_pinned_simulator_and_only_once() {
    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let phone = pinned(&host, &holds, "FAKE-IPHONE");
    let tablet = pinned(&host, &holds, "FAKE-IPAD");
    assert!(
        host.session
            .start_with_services("lean".into(), true)
            .await
            .is_err()
    );
    assert!(
        phone
            .start_with_services("lean".into(), false)
            .await
            .is_err()
    );
    assert!(
        tablet
            .start_with_services("lean".into(), true)
            .await
            .is_err()
    );
    assert!(host.backend.power().is_empty());
    tablet
        .start_with_services("lean".into(), false)
        .await
        .unwrap();
    phone
        .start_with_services("slim".into(), true)
        .await
        .unwrap();
    *holds.refuse_starts.lock().unwrap() = Some("busy".into());
    phone
        .start_with_services("slim".into(), true)
        .await
        .unwrap();
    tablet
        .start_with_services("lean".into(), true)
        .await
        .unwrap();
    assert!(
        phone
            .start_with_services("stock".into(), true)
            .await
            .is_err()
    );
    *holds.refuse_starts.lock().unwrap() = None;
    holds.hold_for_person("FAKE-IPHONE");
    assert!(
        phone
            .start_with_services("lean".into(), true)
            .await
            .is_err()
    );
    assert_eq!(
        host.backend.power(),
        ["boot FAKE-IPAD", "shutdown FAKE-IPHONE", "boot FAKE-IPHONE"]
    );
}

#[tokio::test]
async fn a_profile_start_rechecks_state_and_owner_after_waiting_for_the_device() {
    for (id, running) in [("FAKE-IPHONE", true), ("FAKE-IPAD", false)] {
        for lose_hold in [true, false] {
            let host = Harness::new(vec![]);
            let holds = Arc::new(FakeDeviceHolds::default());
            let session = pinned(&host, &holds, id);
            let lock = host.host.locks.lock(id).await;
            let start = session.start_with_services("lean".into(), running);
            let change = async {
                while holds.calls.lock().unwrap().is_empty() {
                    tokio::task::yield_now().await;
                }
                if lose_hold {
                    holds.hold_for_person(id);
                } else {
                    let mut devices = tether_core::testing::sample_devices("fake");
                    devices
                        .iter_mut()
                        .find(|device| device.id == id)
                        .unwrap()
                        .state = DeviceState::Unavailable;
                    host.backend.set_devices(devices);
                }
                drop(lock);
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(start, change)
            })
            .await
            .unwrap();
            assert!(matches!(result, Err(ToolFailure::Denied(_))), "{result:?}");
            assert!(host.backend.power().is_empty());
        }
    }
}

#[tokio::test]
async fn a_profile_restart_finishes_on_cancellation_and_holds_the_start_turn() {
    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let phone = pinned(&host, &holds, "FAKE-IPHONE");
    let gate = host.backend.hold_boots();
    let token = tokio_util::sync::CancellationToken::new();
    let start = tether_core::device::with_cancellation(
        token.clone(),
        phone.start_with_services("lean".into(), true),
    );
    let cancel = async {
        while host.backend.power().len() < 2 {
            tokio::task::yield_now().await;
        }
        token.cancel();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(start, cancel)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(ToolFailure::Cancelled)));
    assert_eq!(holds.starts.lock().unwrap().len(), 1);
    gate.add_permits(1);
    assert_eq!(
        starts(&holds, 2).await,
        [
            ("begin", "FAKE-IPHONE".into()),
            ("end", "FAKE-IPHONE".into())
        ]
    );
    phone
        .start_with_services("lean".into(), true)
        .await
        .unwrap();
    assert_eq!(
        host.backend.power(),
        ["shutdown FAKE-IPHONE", "boot FAKE-IPHONE"]
    );
}

#[tokio::test]
async fn a_failed_profile_restart_releases_the_turn_without_a_second_attempt() {
    for operation in ["shutdown", "boot"] {
        let host = Harness::new(vec![]);
        let holds = Arc::new(FakeDeviceHolds::default());
        let phone = pinned(&host, &holds, "FAKE-IPHONE");
        host.backend.fail_power(operation, "unavailable");
        assert!(
            phone
                .start_with_services("slim".into(), true)
                .await
                .is_err()
        );
        assert_eq!(starts(&holds, 2).await.len(), 2);
        assert_eq!(
            host.backend.power().len(),
            if operation == "boot" { 2 } else { 1 }
        );
    }
}

#[tokio::test]
async fn release_device_is_offered_only_where_sessions_are_kept() {
    let without = Harness::new(vec![]);
    assert!(!without.host.offers(Tool::ReleaseDevice));
    assert!(
        !without
            .session
            .offered_tools()
            .await
            .contains(&Tool::ReleaseDevice)
    );
    let with = agent(&Arc::new(FakeDeviceHolds::default()));
    assert!(
        with.session
            .offered_tools()
            .await
            .contains(&Tool::ReleaseDevice)
    );
}

#[tokio::test]
async fn an_agents_call_on_a_free_device_takes_it_and_one_on_a_persons_device_is_refused() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    h.text("screenshot", json!({"device": "FAKE-IPHONE"})).await;
    assert!(holds.held_by_agents.lock().unwrap().contains("FAKE-IPHONE"));

    holds.hold_for_person("FAKE-IPAD");
    let refused = h
        .call("boot_device", json!({"device": "FAKE-IPAD"}))
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Failed(m) if m.contains("in use by") && m.contains("another device")),
        "{refused:?}"
    );
    // Refused before anything reached the device, and the activity list says why.
    let ipad = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .find(|device| device.id == "FAKE-IPAD")
        .unwrap();
    assert_eq!(ipad.state, DeviceState::Shutdown);
    let finished = h.feed.finished();
    let last = finished.last().unwrap();
    assert_eq!(last.device_id.as_deref(), Some("FAKE-IPAD"));
    assert!(format!("{:?}", last.outcome).contains("in use by"));

    // A call with no device asks nothing.
    let before = holds.calls.lock().unwrap().len();
    h.text("list_devices", json!({})).await;
    assert_eq!(holds.calls.lock().unwrap().len(), before);
}

#[tokio::test]
async fn release_device_gives_the_device_back_without_taking_it_first() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    h.text("screenshot", json!({"device": "FAKE-IPHONE"})).await;
    let calls = holds.calls.lock().unwrap().len();

    let text = h
        .text("release_device", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert_eq!(
        text,
        "Released Fake iPhone. The next session must wait for cleanup."
    );
    assert!(holds.held_by_agents.lock().unwrap().is_empty());
    assert_eq!(holds.calls.lock().unwrap().len(), calls);

    let again = h
        .text("release_device", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert_eq!(
        again,
        "The agents did not hold Fake iPhone; nothing changed."
    );
    // A person's device is not the agents' to give away.
    holds.hold_for_person("FAKE-IPAD");
    let theirs = h
        .text("release_device", json!({"device": "FAKE-IPAD"}))
        .await;
    assert!(theirs.starts_with("The agents did not hold"), "{theirs}");
    assert!(holds.held_by_person.lock().unwrap().contains("FAKE-IPAD"));
}

#[tokio::test]
async fn a_session_that_does_not_keep_to_the_holds_is_never_asked() {
    // A paired browser's session: the remote control checks its calls itself.
    let holds = Arc::new(FakeDeviceHolds::default());
    let shared = holds.clone();
    let h = Harness::with(vec![], move |t| t.holds = Some(shared));
    holds.hold_for_person("FAKE-IPHONE");
    h.text("screenshot", json!({"device": "FAKE-IPHONE"})).await;
    assert!(holds.calls.lock().unwrap().is_empty());
}

/// A rolling frame buffer host that answers every call, and counts the starts it took.
#[derive(Default)]
struct Buffers {
    starts: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl tether_core::tools::buffer::RollingBufferHost for Buffers {
    async fn buffer(
        &self,
        _: &str,
        call: &tether_core::tools::buffer::BufferCall,
    ) -> Result<tether_core::tools::buffer::BufferResult, String> {
        if call.tool == Tool::BufferStart {
            self.starts
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(tether_core::tools::buffer::BufferResult {
            json: "{}".into(),
            jpeg: None,
        })
    }
}

/// A host with recording, network capture and rolling buffers, whose network starts are allowed.
fn with_leftovers(
    holds: &Arc<FakeDeviceHolds>,
) -> (Harness, Arc<tether_core::network::fake::FakeNetworkHost>) {
    let network = Arc::new(tether_core::network::fake::FakeNetworkHost::default());
    let (shared, holds) = (network.clone(), holds.clone());
    let allow = vec![Some(tether_core::host::ApprovalDecision::AllowForSession)];
    let h = Harness::with(allow, move |t| {
        t.holds = Some(holds);
        t.network = Some(shared);
        t.rolling_buffer = Some(Arc::new(Buffers::default()));
    });
    (h, network)
}

fn running(holds: &FakeDeviceHolds) -> Vec<(&'static str, String, LeftRunning)> {
    holds.running.lock().unwrap().clone()
}

#[tokio::test]
async fn what_an_agent_starts_is_left_to_its_session_until_it_stops_it_itself() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let (h, _) = with_leftovers(&holds);
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE"});
    h.text("start_recording", phone.clone()).await;
    h.text("network_start", phone.clone()).await;
    h.text("buffer_start", phone.clone()).await;
    let device = || "FAKE-IPHONE".to_owned();
    let movie = LeftRunning::Recording {
        path: "/tmp/Fake Recording.mov".into(),
    };
    assert_eq!(
        running(&holds),
        vec![
            ("left", device(), movie.clone()),
            (
                "left",
                device(),
                LeftRunning::NetworkCapture { capture: Some(1) }
            ),
            ("left", device(), LeftRunning::RollingBuffer),
        ]
    );

    h.text("stop_recording", phone.clone()).await;
    h.text("network_stop", phone.clone()).await;
    h.text("buffer_stop", phone.clone()).await;
    assert_eq!(
        running(&holds)[3..],
        [
            ("stopped", device(), movie),
            (
                "stopped",
                device(),
                LeftRunning::NetworkCapture { capture: None }
            ),
            ("stopped", device(), LeftRunning::RollingBuffer),
        ]
    );
    // Reading leaves nothing running.
    h.text("buffer_status", phone.clone()).await;
    h.text("network_status", phone).await;
    assert_eq!(running(&holds).len(), 6);
}

#[tokio::test]
async fn a_capture_an_agents_start_leaves_on_is_left_to_its_session_whoever_started_it() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let (h, network) = with_leftovers(&holds);
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE"});
    // A capture that was on before the agents' start cannot be told apart from one whose stop at
    // the Mac is under way, and which the start turns on again: either way it is theirs now.
    let mut on = tether_core::network::NetworkCaptureStatus::new("FAKE-IPHONE");
    on.is_capturing = true;
    network.set_status(on);
    h.text("network_start", phone.clone()).await;
    let capture = (
        "left",
        "FAKE-IPHONE".to_owned(),
        LeftRunning::NetworkCapture { capture: Some(1) },
    );
    assert_eq!(running(&holds), vec![capture]);
    holds.running.lock().unwrap().clear();
    // A start that fails leaves nothing.
    h.text("start_recording", phone.clone()).await;
    assert_eq!(running(&holds).len(), 1);
    holds.running.lock().unwrap().clear();
    let again = h.call("start_recording", phone).await.unwrap_err();
    assert!(again.to_string().contains("already running"), "{again}");
    assert!(running(&holds).is_empty(), "{:?}", running(&holds));
}

/// A network host whose start finishes `delay` later in a task of its own, as the device's side
/// of a start goes on when the call waiting for it is dropped, and then fails when `fails`, as a
/// start given up on halfway can after turning capture on. With `stays_off`, a start answers
/// without having turned capture on.
#[derive(Default)]
struct OddStarts {
    inner: Arc<tether_core::network::fake::FakeNetworkHost>,
    delay: Duration,
    fails: bool,
    stays_off: bool,
    mac_waiting: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl tether_core::network::NetworkHost for OddStarts {
    async fn status(
        &self,
        device_id: &str,
    ) -> tether_core::network::NetworkResult<tether_core::network::NetworkCaptureStatus> {
        if self
            .mac_waiting
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            // Setup has rolled back and released the proxy lock. The Mac gets
            // the next turn before the agent's separate recovery status.
            assert!(!self.inner.status(device_id).await?.is_capturing);
            self.inner.start_capture(device_id).await?;
        }
        self.inner.status(device_id).await
    }
    async fn start_capture(
        &self,
        device_id: &str,
    ) -> tether_core::network::NetworkResult<tether_core::network::NetworkCaptureStatus> {
        let (inner, delay, id) = (self.inner.clone(), self.delay, device_id.to_owned());
        let started = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            inner.start_capture(&id).await
        });
        let mut status = started.await.unwrap()?;
        if self.stays_off {
            self.inner.stop_capture(device_id).await?;
            status.is_capturing = false;
        }
        if self.fails {
            use tether_core::network::NetworkError;
            let message = "The device stopped answering.".into();
            return Err(if status.is_capturing {
                NetworkError::CaptureLeftRunning {
                    message,
                    capture_id: status.capture_id.unwrap(),
                }
            } else {
                NetworkError::Failed(message)
            });
        }
        Ok(status)
    }
    async fn stop_capture(&self, device_id: &str) -> tether_core::network::NetworkResult<()> {
        self.inner.stop_capture(device_id).await
    }
    async fn requests(
        &self,
        device_id: &str,
    ) -> tether_core::network::NetworkResult<Vec<tether_core::network::NetworkRequest>> {
        self.inner.requests(device_id).await
    }
    async fn body(
        &self,
        request_id: u64,
        part: tether_core::network::NetworkBodyPart,
    ) -> tether_core::network::NetworkResult<Option<tether_core::network::NetworkBody>> {
        self.inner.body(request_id, part).await
    }
    async fn clear(&self, device_id: &str) -> tether_core::network::NetworkResult<()> {
        self.inner.clear(device_id).await
    }
    async fn export_har(
        &self,
        device_id: &str,
        request_ids: Option<Vec<u64>>,
        file: &std::path::Path,
    ) -> tether_core::network::NetworkResult<usize> {
        self.inner.export_har(device_id, request_ids, file).await
    }
    async fn curl_command(&self, request_id: u64) -> tether_core::network::NetworkResult<String> {
        self.inner.curl_command(request_id).await
    }
}

#[tokio::test]
async fn failed_start_does_not_adopt_the_mac_capture_seen_at_recovery() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let shared = holds.clone();
    let network = Arc::new(OddStarts {
        fails: true,
        stays_off: true,
        mac_waiting: true.into(),
        ..Default::default()
    });
    let host = network.clone();
    let allow = vec![Some(tether_core::host::ApprovalDecision::AllowForSession)];
    let h = Harness::with(allow, move |t| {
        t.holds = Some(shared);
        t.network = Some(host);
    });
    h.session.keep_to_device_holds();
    let id = "FAKE-IPHONE";
    let failed = h
        .call("network_start", json!({"device":id}))
        .await
        .unwrap_err();
    assert!(failed.to_string().contains("stopped answering"), "{failed}");
    let mac = network.inner.status(id).await.unwrap();
    assert!(mac.is_capturing);
    assert_eq!(mac.capture_id, Some(2));
    assert!(running(&holds).is_empty(), "{:?}", running(&holds));
    let denied = h
        .call(
            "network_set_conditions",
            json!({"device":id, "preset":"3g"}),
        )
        .await
        .unwrap_err();
    assert!(
        denied.to_string().contains("not started by an agent"),
        "{denied}"
    );
    assert!(holds.release(id).await);
    h.text("network_status", json!({"device":id})).await;
    assert_eq!(network.inner.status(id).await.unwrap(), mac);
    assert!(running(&holds).is_empty());
}

#[tokio::test]
async fn a_capture_that_a_failed_start_still_turned_on_is_left_to_the_agents_session() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let shared = holds.clone();
    let allow = vec![Some(tether_core::host::ApprovalDecision::AllowForSession)];
    let h = Harness::with(allow, move |t| {
        t.holds = Some(shared);
        t.network = Some(Arc::new(OddStarts {
            fails: true,
            ..Default::default()
        }));
    });
    h.session.keep_to_device_holds();
    let failed = h
        .call("network_start", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(
        running(&holds),
        vec![(
            "left",
            "FAKE-IPHONE".to_owned(),
            LeftRunning::NetworkCapture { capture: Some(1) }
        )]
    );
}

#[tokio::test]
async fn a_call_that_keeps_to_no_holds_leaves_nothing_to_them() {
    // A paired browser's session: the remote control cleans up after what it starts itself.
    let holds = Arc::new(FakeDeviceHolds::default());
    let (h, _) = with_leftovers(&holds);
    let phone = json!({"device": "FAKE-IPHONE"});
    h.text("start_recording", phone.clone()).await;
    h.text("network_start", phone.clone()).await;
    h.text("buffer_start", phone.clone()).await;
    h.text("stop_recording", phone.clone()).await;
    h.text("network_stop", phone.clone()).await;
    h.text("buffer_stop", phone).await;
    assert!(running(&holds).is_empty());
    assert!(holds.calls.lock().unwrap().is_empty());
}

/// A recording service whose start finishes `delay` later in a task of its own, as the device's
/// side of a start goes on when the call waiting for it is dropped.
struct SlowRecorder {
    inner: Arc<FakeRecorder>,
    delay: Duration,
}

#[async_trait::async_trait]
impl tether_core::host::RecordingService for SlowRecorder {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<std::path::PathBuf>,
    ) -> Result<tether_core::model::Recording, String> {
        let (inner, delay, id) = (self.inner.clone(), self.delay, device_id.to_owned());
        let started = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            inner.start_recording(&id, path).await
        });
        started.await.unwrap()
    }

    async fn stop_recording(&self, device_id: &str) -> Result<std::path::PathBuf, String> {
        self.inner.stop_recording(device_id).await
    }
}

/// Makes `tool` as an MCP client would and cancels it `after` that long, as the MCP connection
/// does with a cancelled request: the call sees the cancellation, and is dropped a second later
/// if it is not over by then.
async fn cancelled_after(
    h: &Harness,
    tool: &str,
    arguments: Value,
    after: Duration,
) -> Result<String, ToolFailure> {
    let Value::Object(arguments) = arguments else {
        unreachable!()
    };
    let token = tokio_util::sync::CancellationToken::new();
    let session = &h.session;
    let call = tether_core::device::with_cancellation(token.clone(), async move {
        session.call(tool, &arguments).await
    });
    tokio::pin!(call);
    let canceller = token.clone();
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(after).await;
        canceller.cancel();
    });
    let outcome = tokio::select! {
        outcome = &mut call => outcome,
        _ = token.cancelled() => tokio::time::timeout(Duration::from_secs(1), &mut call)
            .await
            .unwrap_or(Err(ToolFailure::Cancelled)),
    };
    cancel.abort();
    outcome.map(|output| output.joined_text())
}

/// Waits up to five seconds until the agents' calls have reported `count` starts and stops.
async fn reported(
    holds: &FakeDeviceHolds,
    count: usize,
) -> Vec<(&'static str, String, LeftRunning)> {
    for _ in 0..500 {
        if running(holds).len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    running(holds)
}

#[tokio::test]
async fn a_network_start_cancelled_before_capture_is_on_leaves_the_capture_to_the_session() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let network = Arc::new(tether_core::network::fake::FakeNetworkHost::default());
    let (shared, inner) = (holds.clone(), network.clone());
    let allow = vec![Some(tether_core::host::ApprovalDecision::AllowForSession)];
    let h = Harness::with(allow, move |t| {
        t.holds = Some(shared);
        t.network = Some(Arc::new(OddStarts {
            inner,
            delay: Duration::from_millis(300),
            ..Default::default()
        }));
    });
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE"});
    let answer = cancelled_after(
        &h,
        "network_start",
        phone.clone(),
        Duration::from_millis(50),
    );
    let answer = answer.await;
    assert!(matches!(answer, Err(ToolFailure::Cancelled)), "{answer:?}");

    // The capture came up after the agent was told the call was cancelled: it runs on with the
    // agents' session, which stops it when it ends, unless the agents stop it first.
    let device = || "FAKE-IPHONE".to_owned();
    let left = (
        "left",
        device(),
        LeftRunning::NetworkCapture { capture: Some(1) },
    );
    assert_eq!(reported(&holds, 1).await, vec![left.clone()]);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(running(&holds).len(), 1);
    assert!(network.status("FAKE-IPHONE").await.unwrap().is_capturing);
    h.text("network_stop", phone).await;
    let stopped = (
        "stopped",
        device(),
        LeftRunning::NetworkCapture { capture: None },
    );
    assert_eq!(running(&holds), vec![left, stopped]);
    assert!(!network.status("FAKE-IPHONE").await.unwrap().is_capturing);
}

#[tokio::test]
async fn a_network_start_that_leaves_capture_off_is_not_said_to_be_stopped() {
    // Even when the agents' session has ended: nothing runs, so nothing was stopped.
    let holds = Arc::new(FakeDeviceHolds::default());
    holds
        .stops_at_once
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let shared = holds.clone();
    let allow = vec![Some(tether_core::host::ApprovalDecision::AllowForSession)];
    let h = Harness::with(allow, move |t| {
        t.holds = Some(shared);
        t.network = Some(Arc::new(OddStarts {
            stays_off: true,
            ..Default::default()
        }));
    });
    h.session.keep_to_device_holds();
    let answer = h
        .text("network_start", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert!(answer.starts_with("Started network capture"), "{answer}");
    assert!(running(&holds).is_empty(), "{:?}", running(&holds));
}

/// A recording whose start takes `delay`, by an agent whose call is cancelled 50 ms in: the
/// recording runs on with the agents' session, and their stop finishes it.
async fn cancel_a_slow_recording(delay: Duration) {
    let holds = Arc::new(FakeDeviceHolds::default());
    let recorder = Arc::new(FakeRecorder::default());
    let (shared, inner) = (holds.clone(), recorder.clone());
    let h = Harness::with(vec![], move |t| {
        t.holds = Some(shared);
        t.recording = Some(Arc::new(SlowRecorder { inner, delay }));
    });
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE"});
    let answer = cancelled_after(
        &h,
        "start_recording",
        phone.clone(),
        Duration::from_millis(50),
    );
    assert!(matches!(answer.await, Err(ToolFailure::Cancelled)));

    let device = || "FAKE-IPHONE".to_owned();
    let movie = LeftRunning::Recording {
        path: "/tmp/Fake Recording.mov".into(),
    };
    assert_eq!(
        reported(&holds, 1).await,
        vec![("left", device(), movie.clone())]
    );
    assert!(recorder.recording.lock().unwrap().is_some());
    let stopped = h.text("stop_recording", phone).await;
    assert!(stopped.contains("/tmp/Fake Recording.mov"), "{stopped}");
    assert!(recorder.recording.lock().unwrap().is_none());
    assert_eq!(running(&holds)[1..], [("stopped", device(), movie)]);
}

#[tokio::test]
async fn a_recording_start_that_outlives_the_cancel_grace_is_left_to_the_session() {
    cancel_a_slow_recording(Duration::from_millis(1500)).await;
}

#[tokio::test]
async fn a_recording_start_that_ends_within_the_cancel_grace_is_left_to_the_session_too() {
    cancel_a_slow_recording(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn a_start_the_mac_stops_at_once_is_not_said_to_run() {
    // The agents' session on the device ended while the call ran: the Mac stops what it started.
    let holds = Arc::new(FakeDeviceHolds::default());
    holds
        .stops_at_once
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (h, _) = with_leftovers(&holds);
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE"});
    for (tool, what) in [
        ("start_recording", "The recording"),
        ("network_start", "Network capture"),
        ("buffer_start", "The rolling frame buffer"),
    ] {
        let answer = h.text(tool, phone.clone()).await;
        let stopped = format!("{what} on Fake iPhone is scheduled to stop");
        assert!(answer.starts_with(&stopped), "{tool}: {answer}");
        assert!(!answer.contains("Call stop_recording"), "{answer}");
        // The movie is offered to no one: it may hold the next holder's first frames.
        assert!(!answer.contains("/tmp/"), "{answer}");
    }
    // Nothing was stopped twice.
    assert_eq!(running(&holds).len(), 3);
    assert!(running(&holds).iter().all(|(event, ..)| *event == "left"));
}

/// A rolling buffer that takes `0` to start.
struct SlowBuffers(Duration);

#[async_trait::async_trait]
impl tether_core::tools::buffer::RollingBufferHost for SlowBuffers {
    async fn buffer(
        &self,
        _: &str,
        _: &tether_core::tools::buffer::BufferCall,
    ) -> Result<tether_core::tools::buffer::BufferResult, String> {
        tokio::time::sleep(self.0).await;
        Ok(tether_core::tools::buffer::BufferResult {
            json: "{}".into(),
            jpeg: None,
        })
    }
}

/// The answer to a call that starts a recording and a buffer slowly, on a Mac that stops them at
/// once. A person takes the device before the first of them has started.
async fn answer_to_a_slow_start(tool: &str, arguments: Value) -> (Harness, Result<String, String>) {
    let slow = Duration::from_secs(2);
    let holds = Arc::new(FakeDeviceHolds::default());
    holds
        .stops_at_once
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let shared = holds.clone();
    let h = Harness::with(vec![], move |t| {
        t.holds = Some(shared);
        t.recording = Some(Arc::new(SlowRecorder {
            inner: Arc::new(FakeRecorder::default()),
            delay: slow,
        }));
        t.rolling_buffer = Some(Arc::new(SlowBuffers(slow)));
    });
    h.session.keep_to_device_holds();
    let Value::Object(arguments) = arguments else {
        unreachable!()
    };
    let (answer, ()) = tokio::join!(h.session.call(tool, &arguments), async {
        tokio::time::sleep(slow / 2).await;
        holds.hold_for_person("FAKE-IPHONE");
    });
    let output = answer.unwrap();
    let text = output.joined_text();
    (h, if output.is_error { Err(text) } else { Ok(text) })
}

const SLOW_STARTS: [(&str, &str); 2] = [
    ("start_recording", "The recording"),
    ("buffer_start", "The rolling frame buffer"),
];

/// After a second the device's holder is asked again before a call says what it read. A start
/// that the Mac stops read nothing, so how long it took does not change its answer.
#[tokio::test(start_paused = true)]
async fn a_slow_start_the_mac_stops_says_so_too() {
    for (tool, what) in SLOW_STARTS {
        let (_, answer) = answer_to_a_slow_start(tool, json!({"device": "FAKE-IPHONE"})).await;
        assert_eq!(
            answer.unwrap(),
            format!(
                "{what} on Fake iPhone is scheduled to stop because your session on the device had ended."
            )
        );
    }
}

/// As a step of a batch too. The next step asks the holder itself, so it does not run.
#[tokio::test(start_paused = true)]
async fn a_slow_start_the_mac_stops_says_so_in_a_batch_and_ends_it() {
    for (tool, what) in SLOW_STARTS {
        let stops = format!(
            "Step 1 ({tool}): {what} on Fake iPhone is scheduled to stop because your session on the device had ended."
        );
        let alone = json!({"device": "FAKE-IPHONE", "steps": [{"tool": tool}]});
        let (_, answer) = answer_to_a_slow_start("batch", alone).await;
        assert_eq!(answer.unwrap(), format!("Ran 1 step.\n{stops}"));

        let more = json!({
            "device": "FAKE-IPHONE",
            "steps": [{"tool": tool}, {"tool": "press_button", "button": "home"}],
        });
        let (h, answer) = answer_to_a_slow_start("batch", more).await;
        let text = answer.unwrap_err();
        assert!(text.contains(&stops), "{text}");
        assert!(text.contains("is in use by Someone"), "{text}");
        let phone = h.backend.fake_session("FAKE-IPHONE").unwrap();
        assert!(phone.events().is_empty(), "{:?}", phone.events());
    }
}

/// Waits until the fake has heard `count` start events.
async fn starts(holds: &FakeDeviceHolds, count: usize) -> Vec<(&'static str, String)> {
    for _ in 0..200 {
        if holds.starts.lock().unwrap().len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    holds.starts.lock().unwrap().clone()
}

#[tokio::test]
async fn an_agents_start_of_a_device_takes_the_macs_turn_and_says_how_long_it_waited() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    *holds.start_note.lock().unwrap() =
        Some("It waited 12 seconds for another device on this Mac to start first.".into());
    let text = h.text("boot_device", json!({"device": "FAKE-IPAD"})).await;
    assert_eq!(
        text,
        "Booted Fake iPad. It waited 12 seconds for another device on this Mac to start first."
    );
    assert_eq!(
        starts(&holds, 2).await,
        [
            ("begin", "FAKE-IPAD".to_owned()),
            ("end", "FAKE-IPAD".to_owned())
        ]
    );

    // Booting a device that is already running starts nothing, so it asks nothing.
    holds.starts.lock().unwrap().clear();
    h.text("boot_device", json!({"device": "FAKE-IPAD"})).await;
    // A restart turns the device on again: it takes the turn, and holds it to the end.
    *holds.start_note.lock().unwrap() = None;
    let restarted = h
        .text("restart_device", json!({"device": "FAKE-IPAD"}))
        .await;
    assert_eq!(restarted, "Restarted Fake iPad. It is running again.");
    assert_eq!(
        starts(&holds, 2).await,
        [
            ("begin", "FAKE-IPAD".to_owned()),
            ("end", "FAKE-IPAD".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_start_the_mac_refuses_leaves_the_device_as_it_was() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    *holds.refuse_starts.lock().unwrap() = Some(
        "The agents already keep 1 device started on this Mac, as many as it allows. release_device frees one.".into(),
    );
    let refused = h
        .call("boot_device", json!({"device": "FAKE-IPAD"}))
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Failed(m) if m.contains("release_device frees one")),
        "{refused:?}"
    );
    let ipad = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .find(|device| device.id == "FAKE-IPAD")
        .unwrap();
    assert_eq!(ipad.state, DeviceState::Shutdown);
    // Nothing to end: the turn was never given.
    assert_eq!(starts(&holds, 1).await, [("begin", "FAKE-IPAD".to_owned())]);

    // A start that waited for a place, after which the Mac let the device go, gives the same
    // reason, and not that the agents no longer hold it.
    *holds.refuse_starts.lock().unwrap() =
        Some("running_limit: This Mac already runs as many as it allows.".into());
    *holds.refused_after.lock().unwrap() = Some(Duration::from_millis(1100));
    let boot = json!({"device": "FAKE-IPAD"});
    let refused = h.call("boot_device", boot.clone()).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "running_limit: This Mac already runs as many as it allows."
    );
    assert!(!holds.held_by_agents.lock().unwrap().contains("FAKE-IPAD"));

    // A paired browser's start is the remote control's to queue, not the agents'.
    let browser = Harness::with(vec![], {
        let holds = holds.clone();
        move |t| t.holds = Some(holds)
    });
    holds.starts.lock().unwrap().clear();
    browser
        .text("boot_device", json!({"device": "FAKE-IPAD"}))
        .await;
    assert!(holds.starts.lock().unwrap().is_empty());
}

// MARK: Over the socket

struct Wire {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
    next_id: i64,
    instructions: String,
}

impl Wire {
    async fn connect(path: &std::path::Path) -> Self {
        Self::with_capabilities(path, json!({})).await
    }

    async fn with_capabilities(path: &std::path::Path, capabilities: Value) -> Self {
        let (read, write) = UnixStream::connect(path).await.unwrap().into_split();
        let mut wire = Self {
            lines: BufReader::new(read).lines(),
            write,
            next_id: 1,
            instructions: String::new(),
        };
        let initialized = wire
            .request(
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": capabilities, "clientInfo": {"name": "wire", "version": "1"}}),
            )
            .await;
        wire.instructions = initialized["result"]["instructions"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        wire.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        wire
    }

    async fn send(&mut self, message: Value) {
        self.write
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
                .await
                .expect("a response in time")
                .unwrap()
                .expect("the connection stays open");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                return message;
            }
        }
    }
}

fn text_of(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_a_replay_gives_back_only_devices_no_other_agent_is_using() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let backend = Arc::new(tether_core::testing::FakeBackend::new());
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[1].state = DeviceState::Booted;
    backend.set_devices(devices);
    let (mut host, _home) = host(
        ScriptedApprovals::new(vec![]),
        Arc::new(Feed::default()),
        backend,
    );
    host.holds = Some(holds.clone());
    let path = tether_scratch::socket_path("scoped-holds");
    let server = AgentServer::new(host, path.clone(), "1.0.0");
    server.start().await.unwrap();
    let scoped = json!({"experimental":{tether_core::device_holds::RELEASE_ON_CLOSE:{}}});
    let mut first = Wire::with_capabilities(&path, scoped.clone()).await;
    let mut second = Wire::with_capabilities(&path, scoped).await;
    let screenshot = |device| json!({"name":"screenshot","arguments":{"device":device}});
    first.request("tools/call", screenshot("FAKE-IPHONE")).await;
    second
        .request("tools/call", screenshot("FAKE-IPHONE"))
        .await;
    second.request("tools/call", screenshot("FAKE-IPAD")).await;
    assert_eq!(holds.held_by_agents.lock().unwrap().len(), 2);
    let wait_for_count = async |count| {
        tokio::time::timeout(Duration::from_secs(3), async {
            while holds.held_by_agents.lock().unwrap().len() != count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    };
    drop(second);
    wait_for_count(1).await;
    assert!(holds.held_by_agents.lock().unwrap().contains("FAKE-IPHONE"));
    drop(first);
    wait_for_count(0).await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_agent_connection_keeps_to_the_holds_and_is_told_how() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let approvals = ScriptedApprovals::new(vec![]);
    let feed = Arc::new(Feed::default());
    let backend = Arc::new(tether_core::testing::FakeBackend::new());
    let (mut host, _home) = host(approvals, feed, backend);
    host.holds = Some(holds.clone());
    let path = tether_scratch::socket_path("holds");
    let server = AgentServer::new(host, path.clone(), "1.0.0");
    server.start().await.unwrap();
    let mut wire = Wire::connect(&path).await;

    assert!(wire.instructions.contains("release_device"));
    assert!(wire.instructions.contains("every agent counts as one"));
    let listed = wire.request("tools/list", json!({})).await;
    assert!(
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "release_device")
    );

    holds.hold_for_person("FAKE-IPHONE");
    let refused = wire
        .request(
            "tools/call",
            json!({"name": "screenshot", "arguments": {"device": "FAKE-IPHONE"}}),
        )
        .await;
    assert_eq!(refused["result"]["isError"], true);
    assert!(text_of(&refused).contains("in use by"), "{refused}");
    server.stop().await;

    // Without sessions, nothing about them is said or offered.
    let plain = Harness::new(vec![]);
    let (host, _home) = common::host(
        ScriptedApprovals::new(vec![]),
        Arc::new(Feed::default()),
        plain.backend.clone(),
    );
    let path = tether_scratch::socket_path("no-holds");
    let server = AgentServer::new(host, path.clone(), "1.0.0");
    server.start().await.unwrap();
    let wire = Wire::connect(&path).await;
    assert!(!wire.instructions.contains("release_device"));
    server.stop().await;
}

#[tokio::test]
async fn dropped_boot_keeps_the_start_and_device_turns_until_native_completion() {
    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let id = "FAKE-IPAD";
    let session = pinned(&host, &holds, id);
    let gate = host.backend.hold_boots();
    let args = json!({"device": id});
    {
        let boot = session.call("boot_device", args.as_object().unwrap());
        tokio::pin!(boot);
        tokio::select! {
            result = &mut boot => panic!("boot ended early: {result:?}"),
            _ = async {
                while host.backend.power().is_empty() {
                    tokio::task::yield_now().await;
                }
            } => (),
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("boot never started"),
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(50), host.host.locks.lock(id))
            .await
            .is_err()
    );
    assert_eq!(holds.starts.lock().unwrap().len(), 1);
    gate.add_permits(1);
    assert_eq!(
        starts(&holds, 2).await,
        [("begin", id.into()), ("end", id.into())]
    );
    assert_eq!(host.backend.power(), ["boot FAKE-IPAD"]);
}

#[tokio::test]
async fn dropping_a_queued_boot_never_dispatches_after_the_device_unlocks() {
    let host = Harness::new(vec![]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let id = "FAKE-IPAD";
    let session = pinned(&host, &holds, id);
    let lock = host.host.locks.lock(id).await;
    let args = json!({"device": id});
    {
        tokio::select! {
            result = session.call("boot_device", args.as_object().unwrap()) => panic!("unexpected result: {result:?}"),
            events = starts(&holds, 1) => assert_eq!(events, [("begin", id.into())]),
        }
    }
    drop(lock);
    assert_eq!(
        starts(&holds, 2).await,
        [("begin", id.into()), ("end", id.into())]
    );
    assert!(host.backend.power().is_empty());
}

/// The agents' network cleanup names the capture it stops. After the person at the Mac stops
/// that capture and starts their own, the registration still names the agents' capture, and
/// the new one has another id, so the cleanup leaves it alone (the Swift side checks the id).
#[tokio::test]
async fn the_agents_network_cleanup_names_the_capture_it_stops() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let (h, network) = with_leftovers(&holds);
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE"});
    h.text("network_start", phone).await;
    let theirs = network.status("FAKE-IPHONE").await.unwrap().capture_id;
    assert!(theirs.is_some());
    let left = LeftRunning::NetworkCapture { capture: theirs };
    assert_eq!(running(&holds), vec![("left", "FAKE-IPHONE".into(), left)]);

    // The Mac user stops the agents' capture and starts their own, outside the agents' holds.
    network.stop_capture("FAKE-IPHONE").await.unwrap();
    let mine = network.start_capture("FAKE-IPHONE").await.unwrap();
    assert!(mine.is_capturing);
    assert!(mine.capture_id.is_some());
    assert_ne!(mine.capture_id, theirs);
    assert_eq!(running(&holds).len(), 1);
}

/// Conditions an agent sets end with its session: on a capture started at the Mac they are
/// refused, since that capture outlives the session; on the capture the agents started they
/// apply, since that capture stops with the session.
#[tokio::test]
async fn an_agent_sets_conditions_only_on_the_capture_the_agents_started() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let (h, network) = with_leftovers(&holds);
    h.session.keep_to_device_holds();
    let phone = json!({"device": "FAKE-IPHONE", "preset": "3g"});
    // The Mac user's own capture runs.
    network.start_capture("FAKE-IPHONE").await.unwrap();
    let refused = h
        .call("network_set_conditions", phone.clone())
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("not started by an agent"),
        "{refused}"
    );
    assert!(running(&holds).is_empty());
    assert!(holds.release("FAKE-IPHONE").await);
    let status = network.status("FAKE-IPHONE").await.unwrap();
    assert!(status.is_capturing);
    assert_eq!(status.conditions, None);
    assert!(
        !network.calls().iter().any(|c| c.starts_with("conditions")),
        "{:?}",
        network.calls()
    );

    // Taken over with network_start, the capture is the agents' until their session ends.
    h.text("network_start", json!({"device": "FAKE-IPHONE"}))
        .await;
    let applied = h.text("network_set_conditions", phone.clone()).await;
    assert!(applied.contains("Applied network conditions"), "{applied}");
    assert!(
        network
            .status("FAKE-IPHONE")
            .await
            .unwrap()
            .conditions
            .is_some()
    );

    // Once the Mac user has stopped it and started another, that one is refused too.
    network.stop_capture("FAKE-IPHONE").await.unwrap();
    network.start_capture("FAKE-IPHONE").await.unwrap();
    let refused = h.call("network_set_conditions", phone).await.unwrap_err();
    assert!(
        refused.to_string().contains("not started by an agent"),
        "{refused}"
    );
    assert_eq!(
        network.status("FAKE-IPHONE").await.unwrap().conditions,
        None
    );
}

/// network_set_conditions is agent work: one admitted under a session that ended while it
/// waited for the network turn changes nothing on the device.
#[tokio::test]
async fn a_queued_network_set_conditions_cannot_follow_the_agent_into_its_next_hold() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let (h, network) = with_leftovers(&holds);
    h.session.keep_to_device_holds();
    h.text("network_start", json!({"device": "FAKE-IPHONE"}))
        .await;
    let turn = h
        .host
        .locks
        .work_turn("FAKE-IPHONE", "network capture")
        .await;
    let args = json!({"device": "FAKE-IPHONE", "preset": "offline"});
    let queued = h.call("network_set_conditions", args);
    tokio::pin!(queued);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut queued)
            .await
            .is_err(),
        "network_set_conditions did not wait for the network turn"
    );
    assert!(holds.release("FAKE-IPHONE").await);
    holds.agent_call("FAKE-IPHONE").await.unwrap();
    drop(turn);
    let error = tokio::time::timeout(Duration::from_secs(1), queued)
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("session"), "{error}");
    assert!(
        !network.calls().iter().any(|c| c.starts_with("conditions")),
        "{:?}",
        network.calls()
    );
}
