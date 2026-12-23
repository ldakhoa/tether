use std::collections::HashMap;
use std::sync::Arc;

use super::*;
use crate::locale::LocaleChange;
use crate::model::DevicePlatform;
use crate::settings::{
    BatteryHealth, BatteryStatus, CellularState, Charger, NetworkLatency, NetworkSpeed,
    SettingSupport,
};
use crate::testing::{FakeBackend, FakeEvent, FakeSession, sample_devices, sample_settings};

const SIMULATOR: &str = "FAKE-IPHONE";
const EMULATOR: &str = "FAKE-PIXEL";
const APP: &str = "com.example.Notes";

fn fakes() -> (Arc<FakeBackend>, DeviceRegistry) {
    let mut devices = sample_devices("fake");
    let mut emulator = devices[0].clone();
    emulator.id = EMULATOR.into();
    emulator.name = "Fake Pixel".into();
    emulator.kind = DeviceKind::Emulator;
    emulator.platform = DevicePlatform::Android;
    devices.push(emulator);
    let backend = Arc::new(FakeBackend::with_devices("fake", devices));
    for id in [SIMULATOR, EMULATOR] {
        prepare(&backend, id);
    }
    let registry = DeviceRegistry::new(vec![backend.clone() as _]);
    (backend, registry)
}

fn prepare(backend: &FakeBackend, id: &str) -> Arc<FakeSession> {
    let session = backend.fake_session(id).unwrap();
    session.set_locale_support(
        DeviceLocale::new("en", Some("US".into())),
        LocaleChange::default(),
    );
    session
}

fn arguments(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

/// Every setting an Android emulator reports, none at the value the test sets.
fn emulator_settings() -> DeviceSettingsState {
    DeviceSettingsState {
        battery_level: Some(83),
        charger: Some(Charger::Ac),
        battery_status: Some(BatteryStatus::Charging),
        battery_health: Some(BatteryHealth::Good),
        network_speed: Some(NetworkSpeed::preset("full").unwrap()),
        network_latency: Some(NetworkLatency::preset("none").unwrap()),
        cellular_data: Some(CellularState::Home),
        cellular_voice: Some(CellularState::Home),
        signal_strength: Some(4),
        airplane_mode: Some(false),
        ..sample_settings()
    }
}

/// A value for each setting that differs from [`emulator_settings`].
fn another(key: SettingKey) -> Value {
    match key {
        SettingKey::Appearance => json!("dark"),
        SettingKey::ContentSize => json!("extra-large"),
        SettingKey::ColorFilter => json!("grayscale"),
        SettingKey::LiquidGlass => json!(0.75),
        SettingKey::Volume => json!(0.125),
        SettingKey::BatteryLevel => json!(5),
        SettingKey::Charger => json!("none"),
        SettingKey::BatteryStatus => json!("discharging"),
        SettingKey::BatteryHealth => json!("overheat"),
        SettingKey::NetworkSpeed => json!("gsm"),
        SettingKey::NetworkLatency => json!("umts"),
        SettingKey::CellularData | SettingKey::CellularVoice => json!("roaming"),
        SettingKey::SignalStrength => json!(1),
        _ => json!(true),
    }
}

#[tokio::test]
async fn every_setting_goes_back_to_what_it_was() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(EMULATOR).unwrap();
    session.set_settings(emulator_settings());
    for key in SettingKey::changeable() {
        let arguments = arguments(json!({"setting": key.tool_name(), "value": another(key)}));
        let mut changes = Changes::new(EMULATOR);
        assert!(
            changes.add(
                before(&changes, session.as_ref(), "set_device_setting", &arguments)
                    .await
                    .unwrap_or_else(|why| panic!("{key:?}: {why:?}"))
            )
        );
        let wanted = parsed(key.tool_name(), &another(key)).expect("a value the tool takes");
        session.apply_setting(wanted).await.unwrap();
        assert_ne!(session.settings_now(), emulator_settings(), "{key:?}");
        assert!(changes.put_back(&registry).await, "{key:?}");
        assert_eq!(session.settings_now(), emulator_settings(), "{key:?}");
        assert!(changes.is_empty());
    }
}

#[tokio::test]
async fn the_value_before_the_first_change_counts() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    let mut changes = Changes::new(SIMULATOR);
    for look in ["dark", "light", "dark"] {
        let arguments = arguments(json!({"setting": "appearance", "value": look}));
        assert!(
            changes.add(
                before(&changes, session.as_ref(), "set_device_setting", &arguments)
                    .await
                    .unwrap()
            )
        );
        session
            .apply_setting(parsed("appearance", &json!(look)).unwrap())
            .await
            .unwrap();
    }
    assert!(changes.put_back(&registry).await);
    assert_eq!(session.settings_now(), sample_settings());
}

#[tokio::test]
async fn location_status_bar_language_and_time_zone_go_back() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    let mut changes = Changes::new(SIMULATOR);
    for (tool, given) in [
        ("set_location", json!({"latitude": 48.0, "longitude": 11.0})),
        ("play_route", json!({})),
        ("set_status_bar", json!({"time": "9:41"})),
        ("set_device_language", json!({"language": "de"})),
        ("set_time_zone", json!({"time_zone": "Asia/Tokyo"})),
        (
            "simulate_biometric",
            json!({"action": "enroll", "sensor": "face_id"}),
        ),
    ] {
        assert!(
            changes.add(
                before(&changes, session.as_ref(), tool, &arguments(given))
                    .await
                    .unwrap()
            )
        );
    }
    session
        .set_simulated_location(Some(GeoLocation::new(48.0, 11.0)))
        .await
        .unwrap();
    session
        .set_status_bar_override(Some(&Default::default()))
        .await
        .unwrap();
    session
        .set_locale(&DeviceLocale::new("de", None))
        .await
        .unwrap();
    utility(session.as_ref(), "timezone", Some("Asia/Tokyo"))
        .await
        .unwrap();
    utility(session.as_ref(), "face_id", Some("enroll"))
        .await
        .unwrap();

    // The list is what the Mac writes down before a change, so it has to survive the disk.
    let written = serde_json::to_string(&changes).unwrap();
    let mut changes: Changes = serde_json::from_str(&written).unwrap();
    assert!(changes.put_back(&registry).await);
    assert_eq!(session.settings_now().simulated_location, None);
    assert_eq!(session.status_bar_now(), None);
    assert_eq!(
        session.locale_now(),
        Some(DeviceLocale::new("en", Some("US".into())))
    );
    assert_eq!(session.time_zone_now(), None);
    assert!(!session.biometrics_enrolled());
}

#[tokio::test]
async fn clearing_a_location_replaces_the_last_fix_of_the_hold_first() {
    for (device, start) in [(SIMULATOR, SIMULATOR_START), (EMULATOR, EMULATOR_START)] {
        let (backend, registry) = fakes();
        let session = backend.fake_session(device).unwrap();
        let mut changes = Changes::new(device);
        let given = arguments(json!({"latitude": 48.0, "longitude": 11.0}));
        changes.add(
            before(&changes, session.as_ref(), "set_location", &given)
                .await
                .unwrap(),
        );
        session
            .set_simulated_location(Some(GeoLocation::new(48.0, 11.0)))
            .await
            .unwrap();
        session.clear_events();
        assert!(changes.put_back(&registry).await);
        let mut expected = vec![FakeEvent::Location(Some(start))];
        if device == EMULATOR {
            expected.push(FakeEvent::Utility(DeviceUtility::Setting {
                action: LOCATION_CACHE.into(),
                value: Some("37.4219983,-122.084".into()),
                bundle_id: None,
            }));
        }
        expected.push(FakeEvent::Location(None));
        assert_eq!(session.events(), expected);
    }
}

#[tokio::test]
async fn only_the_first_location_step_in_a_hold_reads_the_emulator_switch() {
    let (backend, _) = fakes();
    let session = backend.fake_session(EMULATOR).unwrap();
    let mut changes = Changes::new(EMULATOR);
    for tool in ["play_route", "set_location", "clear_location", "play_route"] {
        let undo = before(&changes, session.as_ref(), tool, &Map::new())
            .await
            .unwrap();
        assert_eq!(undo.is_empty(), !changes.is_empty());
        assert!(changes.add(undo));
    }
    assert_eq!(
        session.events(),
        [FakeEvent::Utility(DeviceUtility::Setting {
            action: LOCATION_SWITCH.into(),
            value: None,
            bundle_id: None,
        })]
    );
    assert_eq!(
        before(
            &changes,
            session.as_ref(),
            "set_device_setting",
            &Map::new()
        )
        .await,
        Err(Unreadable::NotThisDevice)
    );
}

#[tokio::test]
async fn a_fixed_position_is_checked_against_the_request_even_after_a_route() {
    let (backend, _) = fakes();
    let session = backend.fake_session(EMULATOR).unwrap();
    session
        .set_simulated_location(Some(GeoLocation::new(48.0, 11.0)))
        .await
        .unwrap();
    session.clear_events();
    let target = arguments(json!({"latitude": 49.5, "longitude": 10.0}));
    confirm_location(session.as_ref(), &target).await.unwrap();
    assert!(
        confirm_location(session.as_ref(), &Map::new())
            .await
            .is_err()
    );
    assert_eq!(
        session.events(),
        [FakeEvent::Utility(DeviceUtility::Setting {
            action: "location_fix".into(),
            value: Some("49.5,10".into()),
            bundle_id: None,
        })]
    );
}

#[tokio::test]
async fn the_emulator_must_confirm_the_recorded_fix_even_after_a_restart() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(EMULATOR).unwrap();
    let original = GeoLocation::new(48.0, 11.0);
    session
        .set_simulated_location(Some(original))
        .await
        .unwrap();
    session.clear_events();
    let mut changes = Changes::new(EMULATOR);
    changes.add(
        before(&changes, session.as_ref(), "clear_location", &Map::new())
            .await
            .unwrap(),
    );
    let check = |value| {
        FakeEvent::Utility(DeviceUtility::Setting {
            action: LOCATION_CACHE.into(),
            value,
            bundle_id: None,
        })
    };
    assert_eq!(
        session.events(),
        [FakeEvent::Utility(DeviceUtility::Setting {
            action: LOCATION_SWITCH.into(),
            value: None,
            bundle_id: None,
        })]
    );
    let mut loaded: Changes = serde_json::from_value(json!(changes)).unwrap();
    session.set_simulated_location(None).await.unwrap();
    session.clear_events();
    assert!(loaded.put_back(&registry).await);
    assert_eq!(
        session.events(),
        [
            FakeEvent::Location(Some(original)),
            check(Some("48,11".into()))
        ]
    );
}

#[tokio::test]
async fn an_interrupted_probe_only_needs_the_switch_restored() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(EMULATOR).unwrap();
    let mut changes = Changes::new(EMULATOR);
    assert!(changes.add(vec![Undo::LocationSwitch]));
    let mut loaded: Changes = serde_json::from_value(json!(changes)).unwrap();
    assert!(loaded.put_back(&registry).await);
    assert!(loaded.is_empty());
    assert_eq!(
        session.events(),
        [FakeEvent::Utility(DeviceUtility::Setting {
            action: LOCATION_SWITCH.into(),
            value: Some("on".into()),
            bundle_id: None,
        })]
    );
}

#[tokio::test]
async fn a_location_set_before_the_hold_goes_back_unchanged() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    let original = GeoLocation::new(48.0, 11.0);
    session
        .set_simulated_location(Some(original))
        .await
        .unwrap();
    let mut changes = Changes::new(SIMULATOR);
    changes.add(
        before(&changes, session.as_ref(), "clear_location", &Map::new())
            .await
            .unwrap(),
    );
    session.set_simulated_location(None).await.unwrap();
    session.clear_events();
    assert!(changes.put_back(&registry).await);
    assert_eq!(session.events(), [FakeEvent::Location(Some(original))]);
}

#[tokio::test]
async fn permissions_go_back_to_the_recorded_decisions() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    session.set_permission(APP, "camera", "denied");
    session.set_permission("com.example.Other", "camera", "granted");
    let had = session.permissions_now(APP);
    let given = arguments(json!({"bundle_id": APP, "service": "camera", "action": "grant"}));
    let mut changes = Changes::new(SIMULATOR);
    changes.add(
        before(&changes, session.as_ref(), "set_app_permission", &given)
            .await
            .unwrap(),
    );
    for service in [PrivacyService::Camera, PrivacyService::Microphone] {
        session
            .change_permission(PermissionChange::Grant, service, Some(APP))
            .await
            .unwrap();
    }
    assert!(changes.put_back(&registry).await);
    assert_eq!(session.permissions_now(APP), had);
    assert_eq!(session.permissions_now("com.example.Other").len(), 1);
}

#[tokio::test]
async fn an_app_that_was_removed_needs_no_permissions_back() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    let given = arguments(json!({"bundle_id": APP}));
    let mut changes = Changes::new(SIMULATOR);
    changes.add(
        before(&changes, session.as_ref(), "set_app_permission", &given)
            .await
            .unwrap(),
    );
    session.set_apps(Vec::new());
    session.clear_events();
    assert!(changes.put_back(&registry).await);
    assert_eq!(session.events(), []);
}

#[tokio::test]
async fn a_setting_that_cannot_be_read_is_refused() {
    let (backend, _) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    let changes = Changes::new(SIMULATOR);
    let ask = |setting: &str| arguments(json!({"setting": setting, "value": 1}));
    assert_eq!(
        before(
            &changes,
            session.as_ref(),
            "set_device_setting",
            &ask("battery_level")
        )
        .await,
        Err(Unreadable::NotThisDevice)
    );
    assert_eq!(
        before(
            &changes,
            session.as_ref(),
            "set_device_setting",
            &ask("posture")
        )
        .await,
        Err(Unreadable::NotThisDevice)
    );
    session.set_settings(DeviceSettingsState {
        volume: None,
        ..sample_settings()
    });
    assert_eq!(
        before(
            &changes,
            session.as_ref(),
            "set_device_setting",
            &ask("volume")
        )
        .await,
        Err(Unreadable::Now)
    );
    session.set_permission(APP, "camera", "unknown");
    assert_eq!(
        before(
            &changes,
            session.as_ref(),
            "set_app_permission",
            &arguments(json!({"bundle_id": APP}))
        )
        .await,
        Err(Unreadable::Now)
    );
}

#[test]
fn a_battery_value_that_cannot_be_read_stops_a_change_of_any_of_them() {
    let mut support = DeviceSettingsSupport::all();
    let state = DeviceSettingsState {
        battery_health: None,
        ..emulator_settings()
    };
    for key in BATTERY {
        assert_eq!(
            settings_before(&support, &state, key),
            Err(Unreadable::Now),
            "{key:?}"
        );
    }
    assert_eq!(
        settings_before(&support, &state, SettingKey::AirplaneMode).map(|undo| undo.len()),
        Ok(1)
    );
    // A value the device does not have at all is nothing to put back.
    support.set(
        SettingKey::BatteryHealth,
        SettingSupport::Unsupported("Not here.".into()),
    );
    assert_eq!(
        settings_before(&support, &state, SettingKey::BatteryLevel).map(|undo| undo.len()),
        Ok(3)
    );
}

#[tokio::test]
async fn a_failed_part_stays_for_the_next_try() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(SIMULATOR).unwrap();
    let mut changes = Changes::new(SIMULATOR);
    changes.add(
        before(
            &changes,
            session.as_ref(),
            "set_device_setting",
            &arguments(json!({"setting": "appearance", "value": "dark"})),
        )
        .await
        .unwrap(),
    );
    changes.add(vec![Undo::StatusBar]);
    session
        .apply_setting(parsed("appearance", &json!("dark")).unwrap())
        .await
        .unwrap();
    session.set_unsupported_settings(HashMap::from([(
        SettingKey::Appearance,
        "Not now.".to_owned(),
    )]));
    assert!(!changes.put_back(&registry).await);
    assert_eq!(changes.undo.len(), 1);
    session.set_unsupported_settings(HashMap::new());
    assert!(changes.put_back(&registry).await);
    assert_eq!(session.settings_now(), sample_settings());
}

#[tokio::test]
async fn a_device_left_off_is_put_back_and_turned_off_again() {
    let (backend, registry) = fakes();
    let mut changes = Changes::new(SIMULATOR);
    changes.add(vec![Undo::StatusBar]);
    registry.shutdown(SIMULATOR).await.unwrap();
    // The first try starts the device and cannot stop it. The second must still turn it off.
    backend.fail_power("shutdown", "Not now.");
    assert!(!changes.put_back(&registry).await);
    assert!(!changes.is_empty());
    let mut changes: Changes =
        serde_json::from_str(&serde_json::to_string(&changes).unwrap()).unwrap();
    backend.stop_failing_power();
    assert!(changes.put_back(&registry).await);
    assert!(changes.is_empty());
    let device = registry
        .listed_virtual_device(SIMULATOR)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.state, DeviceState::Shutdown);
}

#[tokio::test]
async fn a_device_turned_off_between_two_tries_stays_off() {
    let (backend, registry) = fakes();
    let session = prepare(&backend, SIMULATOR);
    session.set_unsupported_settings(HashMap::from([(
        SettingKey::Appearance,
        "Not now.".to_owned(),
    )]));
    let mut changes = Changes::new(SIMULATOR);
    changes.add(vec![Undo::Setting {
        setting: "appearance".into(),
        value: json!("dark"),
    }]);
    assert!(!changes.put_back(&registry).await);
    // The hold had started this simulator, so the Mac turns it off after the first try.
    registry.shutdown(SIMULATOR).await.unwrap();
    session.set_unsupported_settings(HashMap::new());
    assert!(changes.put_back(&registry).await);
    let device = registry
        .listed_virtual_device(SIMULATOR)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(device.state, DeviceState::Shutdown);
}

#[tokio::test]
async fn a_device_that_is_gone_needs_nothing() {
    let (backend, registry) = fakes();
    let mut changes = Changes::new(SIMULATOR);
    changes.add(vec![Undo::StatusBar]);
    backend.set_devices(Vec::new());
    assert!(changes.put_back(&registry).await);
    assert!(changes.is_empty());
}

#[tokio::test]
async fn a_call_is_ended_once() {
    let (backend, registry) = fakes();
    let session = backend.fake_session(EMULATOR).unwrap();
    let ring = arguments(json!({"number": "5550100", "action": "ring"}));
    let mut changes = Changes::new(EMULATOR);
    changes.add(
        before(&changes, session.as_ref(), "incoming_call", &ring)
            .await
            .unwrap(),
    );
    changes.call_ended("5550199");
    assert!(!changes.is_empty());
    session.clear_events();
    assert!(changes.put_back(&registry).await);
    assert_eq!(
        session.events(),
        [FakeEvent::EmulatorEvent(EmulatorEvent::EndCall {
            number: "5550100".into()
        })]
    );
    changes.add(
        before(&changes, session.as_ref(), "incoming_call", &ring)
            .await
            .unwrap(),
    );
    changes.call_ended("5550100");
    assert!(changes.is_empty());
}

#[test]
fn the_list_has_a_bound() {
    let mut changes = Changes::new(EMULATOR);
    for number in 0..MAX_CHANGES {
        assert!(changes.add(vec![Undo::Call {
            number: number.to_string()
        }]));
    }
    assert!(!changes.add(vec![Undo::StatusBar]));
    // What is in the list already still counts as added.
    assert!(changes.add(vec![Undo::Call { number: "0".into() }]));
}
