//! The settings and location tools, the log and report limits, and the three fixes to
//! `describe_ui`, `type_text` and `wait_for`, against the scripted host.

mod common;

use std::collections::HashMap;
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use serde_json::{Value, json};
use tether_core::model::*;
use tether_core::settings::*;
use tether_core::testing::{FakeEvent, sample_devices};
use tether_core::tools::{Tool, ToolFailure, ToolOutput};

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn invalid(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Invalid(message)) => message,
        other => panic!("expected invalid params, got {other:?}"),
    }
}

/// The events the fake device recorded that are settings or location changes.
fn changes(h: &Harness) -> Vec<FakeEvent> {
    h.phone()
        .events()
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                FakeEvent::Setting(_) | FakeEvent::Location(_) | FakeEvent::Route(..)
            )
        })
        .collect()
}

fn volume_unsupported() -> HashMap<SettingKey, String> {
    HashMap::from([(
        SettingKey::Volume,
        "Only iPhone and iPad simulators have volume buttons, which set the volume.".to_owned(),
    )])
}

// MARK: Catalogue

#[test]
fn the_new_tools_are_described_for_an_agent_and_need_no_approval() {
    let tools = [
        Tool::GetDeviceSettings,
        Tool::SetDeviceSetting,
        Tool::SetLocation,
        Tool::ClearLocation,
        Tool::PlayRoute,
    ];
    for tool in tools {
        assert!(!tool.needs_approval(), "{}", tool.name());
        assert!(tool.description().len() > 40, "{}", tool.name());
        assert_eq!(tool.input_schema()["type"], "object");
        assert!(tool.input_schema()["properties"]["device"].is_object());
    }
    assert!(Tool::GetDeviceSettings.annotations().read_only);
    for tool in &tools[1..] {
        assert!(
            !tool.is_network() && tool.is_serialized(),
            "{}",
            tool.name()
        );
        assert!(!tool.annotations().read_only);
        assert_eq!(tool.annotations().destructive, Some(false));
    }
    assert_eq!(Tool::PlayRoute.annotations().idempotent, Some(false));

    // The setting names are an enum in the schema, taken from the model.
    let schema = Tool::SetDeviceSetting.input_schema();
    let names: Vec<&str> = schema["properties"]["setting"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "appearance",
            "text_size",
            "increase_contrast",
            "reduce_motion",
            "reduce_transparency",
            "show_borders",
            "voice_over",
            "slow_animations",
            "color_filter",
            "liquid_glass",
            "volume",
            "battery_level",
            "charger",
            "battery_status",
            "battery_health",
            "network_speed",
            "network_latency",
            "cellular_data",
            "cellular_voice",
            "signal_strength",
            "airplane_mode",
            "posture",
            "hinge_angle"
        ]
    );
    assert_eq!(schema["required"], json!(["setting", "value"]));
    let route = Tool::PlayRoute.input_schema();
    assert_eq!(route["properties"]["points"]["maxItems"], 500);
    assert_eq!(
        Tool::SetLocation.input_schema()["properties"]["latitude"]["maximum"],
        90
    );
}

// MARK: get_device_settings

#[tokio::test]
async fn reads_every_setting_and_what_is_supported() {
    let h = Harness::new(vec![]);
    let text = h.text("get_device_settings", json!({})).await;
    assert_eq!(
        text.lines().skip(1).collect::<Vec<_>>(),
        [
            "appearance: light",
            "text_size: large",
            "increase_contrast: off",
            "reduce_motion: off",
            "reduce_transparency: off",
            "show_borders: off",
            "voice_over: off",
            "slow_animations: off",
            "color_filter: none",
            "liquid_glass: 0",
            // The sample device is an iPhone simulator, whose volume is its own.
            "volume: 0.5 (the simulator's own volume, applied on top of the Mac's volume; 0 mutes it)",
            "location: not simulated (the device uses its own)",
            // The sample device has no emulated hardware, and cannot read or change its
            // language and region.
            "This device cannot change:",
            "- battery_level, charger, battery_status, battery_health, network_speed, network_latency, cellular_data, cellular_voice, signal_strength: Only an Android emulator has an emulated battery, network link and cellular radio.",
            "- airplane_mode: Only an Android device has airplane mode to set.",
            "- language and region: this device does not support it.",
            "Change one with set_device_setting; use set_location, clear_location and play_route for the location.",
        ],
        "{text}"
    );
    assert!(text.starts_with("Settings of "), "{text}");
}

#[tokio::test]
async fn unsupported_settings_are_listed_with_the_device_s_reason() {
    let h = Harness::new(vec![]);
    h.phone().set_unsupported_settings(HashMap::from([
        (
            SettingKey::Volume,
            "Only iPhone and iPad simulators have volume buttons, which set the volume.".to_owned(),
        ),
        (
            SettingKey::SimulatedLocation,
            "This device cannot simulate a location.".to_owned(),
        ),
    ]));
    let text = h.text("get_device_settings", json!({})).await;
    assert!(text.contains("\nappearance: light\n"), "{text}");
    assert!(!text.contains("\nvolume: "), "{text}");
    assert!(text.contains("This device cannot change:"), "{text}");
    assert!(
        text.contains(
            "- volume: Only iPhone and iPad simulators have volume buttons, which set the volume."
        ),
        "{text}"
    );
    assert!(
        text.contains("- location: This device cannot simulate a location."),
        "{text}"
    );
}

// MARK: set_device_setting

#[tokio::test]
async fn sets_appearance_and_reads_it_back() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "appearance", "value": "dark"}),
        )
        .await;
    assert!(
        text.ends_with(
            "Set appearance to dark on Fake iPhone. The device reports appearance: dark."
        ) || text.contains(" The device reports appearance: dark."),
        "{text}"
    );
    assert_eq!(
        changes(&h),
        vec![FakeEvent::Setting(DeviceSetting::Appearance(
            Appearance::Dark
        ))]
    );
    assert_eq!(h.phone().settings_now().appearance, Some(Appearance::Dark));
    let after = h.text("get_device_settings", json!({})).await;
    assert!(after.contains("\nappearance: dark\n"), "{after}");
    let activity = h.feed.finished();
    assert!(
        activity
            .iter()
            .any(|a| a.summary.starts_with("Set appearance to dark")),
        "{activity:?}"
    );
}

#[tokio::test]
async fn every_setting_takes_its_own_kind_of_value() {
    let h = Harness::new(vec![]);
    let cases = [
        (
            json!({"setting": "text_size", "value": "accessibility-large"}),
            "text_size: accessibility-large",
        ),
        (
            json!({"setting": "increase_contrast", "value": true}),
            "increase_contrast: on",
        ),
        (
            json!({"setting": "reduce_motion", "value": "true"}),
            "reduce_motion: on",
        ),
        (
            json!({"setting": "reduce_transparency", "value": true}),
            "reduce_transparency: on",
        ),
        (
            json!({"setting": "show_borders", "value": true}),
            "show_borders: on",
        ),
        (
            json!({"setting": "slow_animations", "value": true}),
            "slow_animations: on",
        ),
        (
            json!({"setting": "color_filter", "value": "grayscale"}),
            "color_filter: grayscale",
        ),
        (
            json!({"setting": "liquid_glass", "value": 0.75}),
            "liquid_glass: 0.75",
        ),
        (
            json!({"setting": "volume", "value": 0.2}),
            "volume: 0.2 (the simulator's own volume, applied on top of the Mac's volume; 0 mutes it)",
        ),
    ];
    for (arguments, expected) in cases {
        h.text("set_device_setting", arguments).await;
        let text = h.text("get_device_settings", json!({})).await;
        assert!(text.lines().any(|l| l == expected), "{expected} in\n{text}");
    }
    assert_eq!(changes(&h).len(), 9);
}

#[tokio::test]
async fn volume_zero_mutes_an_ios_simulator_and_says_the_mac_is_untouched() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "volume", "value": 0}),
        )
        .await;
    assert!(
        text.starts_with("Set volume to 0 on Fake iPhone. The device reports volume: 0."),
        "{text}"
    );
    assert!(
        text.contains("The simulator's apps are muted; the Mac's volume and its other apps are unchanged. It lasts until the simulator restarts"),
        "{text}"
    );
    assert_eq!(
        changes(&h),
        vec![FakeEvent::Setting(DeviceSetting::Volume(0.0))]
    );
    let settings = h.text("get_device_settings", json!({})).await;
    assert!(
        settings.lines().any(|l| l
            == "volume: 0 (muted: the simulator's apps play nothing; the Mac's volume is unchanged)"),
        "{settings}"
    );

    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "volume", "value": 0.5}),
        )
        .await;
    assert!(
        text.contains("This is the simulator's own volume, applied on top of the Mac's volume, which no tool changes; set it to 0 to mute the simulator."),
        "{text}"
    );
    assert!(!text.contains("muted"), "{text}");
}

#[tokio::test]
async fn volume_on_a_device_that_is_not_an_ios_simulator_has_no_simulator_note() {
    let h = Harness::new(vec![]);
    let mut devices = sample_devices("fake");
    let mut android = devices[0].clone();
    android.id = "FAKE-ANDROID".into();
    android.name = "Fake Pixel".into();
    android.kind = DeviceKind::Emulator;
    android.platform = DevicePlatform::Android;
    devices.push(android);
    h.backend.set_devices(devices);
    let text = h
        .text(
            "set_device_setting",
            json!({"device": "FAKE-ANDROID", "setting": "volume", "value": 0}),
        )
        .await;
    assert_eq!(
        text,
        "Set volume to 0 on Fake Pixel. The device reports volume: 0."
    );
    let settings = h
        .text("get_device_settings", json!({"device": "FAKE-ANDROID"}))
        .await;
    assert!(settings.lines().any(|l| l == "volume: 0"), "{settings}");
    let pressed = h
        .text(
            "press_button",
            json!({"device": "FAKE-ANDROID", "button": "volume_down"}),
        )
        .await;
    assert_eq!(pressed, "Pressed the volume down button.");
}

#[tokio::test]
async fn a_volume_button_on_an_ios_simulator_points_to_muting_in_one_step() {
    let h = Harness::new(vec![]);
    let text = h
        .text("press_button", json!({"button": "volume_down"}))
        .await;
    assert_eq!(
        text,
        "Pressed the volume down button. On an iOS simulator a volume button moves the simulator's own volume by one sixteenth, on top of the Mac's volume; to mute it in one step, call set_device_setting with volume 0."
    );
}

#[tokio::test]
async fn voice_over_comes_with_a_warning_about_tapping() {
    let h = Harness::new(vec![]);
    let on = h
        .text(
            "set_device_setting",
            json!({"setting": "voice_over", "value": true}),
        )
        .await;
    assert!(on.contains("double tap activates"), "{on}");
    let off = h
        .text(
            "set_device_setting",
            json!({"setting": "voice_over", "value": false}),
        )
        .await;
    assert!(!off.contains("double tap"), "{off}");
}

#[tokio::test]
async fn slow_animations_comes_with_a_note_to_wait_longer_and_to_turn_it_off() {
    let h = Harness::new(vec![]);
    let on = h
        .text(
            "set_device_setting",
            json!({"setting": "slow_animations", "value": true}),
        )
        .await;
    assert!(
        on.contains("The device reports slow_animations: on."),
        "{on}"
    );
    assert!(on.contains("ten times longer"), "{on}");
    assert_eq!(h.phone().settings_now().slow_animations, Some(true));
    let off = h
        .text(
            "set_device_setting",
            json!({"setting": "slow_animations", "value": false}),
        )
        .await;
    assert!(!off.contains("ten times"), "{off}");
    assert_eq!(h.phone().settings_now().slow_animations, Some(false));
}

#[tokio::test]
async fn an_unsupported_setting_fails_naming_what_is_supported() {
    let h = Harness::new(vec![]);
    h.phone().set_unsupported_settings(volume_unsupported());
    let message = failure(
        h.call(
            "set_device_setting",
            json!({"setting": "volume", "value": 0.3}),
        )
        .await,
    );
    assert!(
        message.ends_with(
            " cannot change volume: Only iPhone and iPad simulators have volume buttons, which set the volume. It can change: appearance, text_size, increase_contrast, reduce_motion, reduce_transparency, show_borders, voice_over, slow_animations, color_filter, liquid_glass."
        ),
        "{message}"
    );
    assert!(changes(&h).is_empty(), "the device was not asked");
}

#[tokio::test]
async fn a_device_that_supports_nothing_says_so() {
    let h = Harness::new(vec![]);
    h.phone().set_unsupported_settings(
        SettingKey::ALL
            .into_iter()
            .map(|key| (key, "A phone's settings belong to its owner.".to_owned()))
            .collect(),
    );
    let message = failure(
        h.call(
            "set_device_setting",
            json!({"setting": "appearance", "value": "dark"}),
        )
        .await,
    );
    assert!(
        message.ends_with(
            " cannot change appearance: A phone's settings belong to its owner. It cannot change any of these settings."
        ),
        "{message}"
    );
}

#[tokio::test]
async fn bad_setting_calls_are_rejected_before_the_device_is_asked() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(
            h.call(
                "set_device_setting",
                json!({"setting": "appearance", "value": "sepia"})
            )
            .await
        ),
        "set_device_setting: \"value\" must be one of \"light\", \"dark\" for appearance."
    );
    assert_eq!(
        invalid(
            h.call(
                "set_device_setting",
                json!({"setting": "volume", "value": 11})
            )
            .await
        ),
        "set_device_setting: \"value\" must be a number from 0 to 1 for volume."
    );
    assert!(
        invalid(
            h.call(
                "set_device_setting",
                json!({"setting": "brightness", "value": 1})
            )
            .await
        )
        .contains("\"setting\" must be one of \"appearance\"")
    );
    assert_eq!(
        invalid(
            h.call("set_device_setting", json!({"setting": "volume"}))
                .await
        ),
        "set_device_setting: \"value\" is required."
    );
    assert!(changes(&h).is_empty());
}

// MARK: Location

#[tokio::test]
async fn sets_and_clears_a_location() {
    let h = Harness::new(vec![]);
    let set = h
        .text(
            "set_location",
            json!({"latitude": 37.3349, "longitude": -122.009}),
        )
        .await;
    assert!(
        set.ends_with(" to 37.3349, -122.0090. Apps see it until clear_location."),
        "{set}"
    );
    let read = h.text("get_device_settings", json!({})).await;
    assert!(read.contains("\nlocation: 37.3349, -122.0090\n"), "{read}");
    let cleared = h.text("clear_location", json!({})).await;
    assert!(cleared.contains("uses its own location again"), "{cleared}");
    assert_eq!(
        changes(&h),
        vec![
            FakeEvent::Location(Some(GeoLocation::new(37.3349, -122.009))),
            FakeEvent::Location(None)
        ]
    );
    assert_eq!(h.phone().settings_now().simulated_location, None);
}

#[tokio::test]
async fn bad_coordinates_never_reach_the_device() {
    let h = Harness::new(vec![]);
    for (arguments, message) in [
        (
            json!({"latitude": 90.5, "longitude": 0}),
            "set_location: \"latitude\" must be a number from -90 to 90.",
        ),
        (
            json!({"latitude": 0, "longitude": 181}),
            "set_location: \"longitude\" must be a number from -180 to 180.",
        ),
        (
            json!({"latitude": "north", "longitude": 0}),
            "set_location: \"latitude\" must be a number.",
        ),
        (
            json!({"longitude": 0}),
            "set_location: \"latitude\" is required.",
        ),
    ] {
        assert_eq!(invalid(h.call("set_location", arguments).await), message);
    }
    let good = json!([{"latitude": 1, "longitude": 2}, {"latitude": 3, "longitude": 4}]);
    for (arguments, message) in [
        (
            json!({"points": [{"latitude": 1, "longitude": 2}]}),
            "play_route: \"points\" must be an array of 2 to 500 points like {\"latitude\": 37.33, \"longitude\": -122.01}.",
        ),
        (
            json!({"points": [{"latitude": 1, "longitude": 2}, {"latitude": 1, "longitude": 200}]}),
            "play_route: point 2: \"longitude\" must be a number from -180 to 180.",
        ),
        (
            json!({"points": good.clone(), "speed": -3}),
            "play_route: \"speed\" must be a number of metres per second from 0.1 to 1000.",
        ),
        (
            json!({"points": good, "speed": 5000}),
            "play_route: \"speed\" must be a number of metres per second from 0.1 to 1000.",
        ),
    ] {
        assert_eq!(invalid(h.call("play_route", arguments).await), message);
    }
    let too_many: Vec<Value> = (0..501)
        .map(|i| json!({"latitude": 0, "longitude": i as f64 / 10.0}))
        .collect();
    assert!(invalid(h.call("play_route", json!({"points": too_many})).await).contains("2 to 500"));
    assert!(changes(&h).is_empty(), "the device was never asked");
}

#[tokio::test]
async fn plays_a_route_at_a_speed() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "play_route",
            json!({
                "points": [
                    {"latitude": 0, "longitude": 0},
                    {"latitude": 0.1, "longitude": 0},
                    {"latitude": 0.1, "longitude": 0.1}
                ],
                "speed": 20
            }),
        )
        .await;
    // 0.1° of latitude and of longitude on the equator are about 11.1 km each.
    assert!(
        text.contains("Playing a route of 3 points (22.2 km)"),
        "{text}"
    );
    assert!(text.contains("at 20 m/s"), "{text}");
    assert!(text.contains("It takes about 18 min "), "{text}");
    assert_eq!(
        changes(&h),
        vec![FakeEvent::Route(
            vec![
                GeoLocation::new(0.0, 0.0),
                GeoLocation::new(0.1, 0.0),
                GeoLocation::new(0.1, 0.1)
            ],
            20.0
        )]
    );
    let default_speed = h
        .text(
            "play_route",
            json!({"points": [{"latitude": 0, "longitude": 0}, {"latitude": 0, "longitude": 0.01}]}),
        )
        .await;
    assert!(default_speed.contains("at 10 m/s"), "{default_speed}");
}

#[tokio::test]
async fn a_device_that_cannot_simulate_a_location_says_so() {
    let h = Harness::new(vec![]);
    h.phone().set_unsupported_settings(HashMap::from([(
        SettingKey::SimulatedLocation,
        "Physical devices take their location from the phone.".to_owned(),
    )]));
    for (tool, arguments) in [
        ("set_location", json!({"latitude": 1, "longitude": 2})),
        ("clear_location", json!({})),
        (
            "play_route",
            json!({"points": [{"latitude": 1, "longitude": 2}, {"latitude": 3, "longitude": 4}]}),
        ),
    ] {
        let message = failure(h.call(tool, arguments).await);
        assert!(
            message.ends_with(
                " cannot simulate a location: Physical devices take their location from the phone."
            ),
            "{message}"
        );
    }
    assert!(changes(&h).is_empty());
}

// MARK: Logs and reports

fn entry(index: u64, message: String) -> LogEntry {
    LogEntry {
        date_is_estimated: false,
        date: UNIX_EPOCH + Duration::from_secs(1_796_292_000 + index),
        level: LogLevel::Error,
        process: "NotesDemo".into(),
        process_id: Some(4242),
        subsystem: None,
        category: None,
        message,
    }
}

#[tokio::test]
async fn structured_logs_keep_tags_and_newest_whole_entries_within_the_byte_limit() {
    let harness = Harness::new(vec![]);
    let mut latest = entry(100, "(com.apple.UIKit) app\nmessage".into());
    latest.category = Some("OpenGLRenderer".into());
    let mut logs: Vec<_> = (0..100)
        .map(|index| entry(index, "\0😎".repeat(900)))
        .collect();
    logs.push(latest);
    harness.phone().set_logs(logs);
    let args = json!({"format":"json", "limit": 101});
    let text = harness.text("read_logs", args.clone()).await;
    assert!(text.len() <= 64 * 1024);
    let result: serde_json::Value = serde_json::from_str(&text).unwrap();
    let entries = result["entries"].as_array().unwrap();
    assert!(entries.len() < 101);
    assert_eq!(result["omitted"], 101 - entries.len());
    assert_eq!(result["at_limit"], true);
    assert!(entries[0]["message"].as_str().unwrap().ends_with('…'));
    let last = entries.last().unwrap();
    assert_eq!(last["message"], "(com.apple.UIKit) app\nmessage");
    assert_eq!(last["category"], "OpenGLRenderer");
    assert!(last["subsystem"].is_null());
    harness.phone().set_logs(vec![]);
    let empty: serde_json::Value =
        serde_json::from_str(&harness.text("read_logs", args).await).unwrap();
    assert_eq!(empty, json!({"entries":[], "omitted":0, "at_limit":false}));
}

#[tokio::test]
async fn logs_are_capped_in_size_and_say_what_was_left_out() {
    let h = Harness::new(vec![]);
    // 200 lines of about 900 bytes: three times the 64 KB cap.
    let logs: Vec<LogEntry> = (0..200)
        .map(|i| entry(i, format!("{i:03} {}", "x".repeat(900))))
        .collect();
    h.phone().set_logs(logs);
    let text = h
        .text("read_logs", json!({"limit": 1000, "level": "debug"}))
        .await;
    assert!(text.len() <= 64 * 1024 + 400, "{} bytes", text.len());
    let first_line = text.lines().next().unwrap();
    assert!(
        first_line.starts_with("… ") && first_line.contains(" older lines left out"),
        "{first_line}"
    );
    assert!(
        first_line
            .contains("Narrow with process, subsystem, text, level or a smaller last_seconds")
    );
    // The newest line survives; the oldest does not.
    assert!(
        text.lines().last().unwrap().contains("199 xxx"),
        "newest kept"
    );
    assert!(!text.contains(" 000 xxx"), "oldest dropped");
}

#[tokio::test]
async fn one_huge_line_is_cut_and_the_line_limit_applies() {
    let h = Harness::new(vec![]);
    let mut logs: Vec<LogEntry> = (0..30).map(|i| entry(i, format!("line {i}"))).collect();
    logs.push(entry(31, "y".repeat(5000)));
    h.phone().set_logs(logs);
    let text = h
        .text("read_logs", json!({"limit": 5, "level": "debug"}))
        .await;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 6, "a note and the newest five lines: {text}");
    assert!(
        lines[0].starts_with("… Showing the newest 5 lines, the limit; older ones may exist."),
        "{}",
        lines[0]
    );
    let long = lines.last().unwrap();
    assert!(
        long.ends_with('…') && long.chars().count() < 1100,
        "{}",
        long.len()
    );
}

#[tokio::test]
async fn a_small_log_comes_back_whole_without_a_note() {
    let h = Harness::new(vec![]);
    let text = h.text("read_logs", json!({"level": "debug"})).await;
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(!text.contains("left out"));
}

#[tokio::test]
async fn an_empty_report_list_says_a_report_can_take_a_minute_and_names_the_wait() {
    let h = Harness::new(vec![]);
    let text = h
        .text("list_crash_reports", json!({"app": "Trailmix"}))
        .await;
    assert_eq!(
        text,
        "No reports for Trailmix on this device. A report can take up to a minute to be written after a crash; call list_crash_reports with wait_seconds to keep looking for one."
    );
    assert!(matches!(
        h.call("list_crash_reports", json!({"wait_seconds": 121}))
            .await,
        Err(ToolFailure::Invalid(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn list_crash_reports_waits_for_a_report_written_after_the_call_began() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let mut reports = phone_reports(&phone).await;
    let old = reports.len();
    let late = DiagnosticReport {
        id: "Trailmix-2026-12-06-120000.ips".into(),
        kind: ReportKind::Crash,
        name: "Trailmix-2026-12-06-120000.ips".into(),
        process_name: "Trailmix".into(),
        bundle_id: Some("com.example.Trailmix".into()),
        date_is_estimated: false,
        date: std::time::SystemTime::now(),
    };
    reports.push(late);
    let writer = tokio::spawn({
        let phone = phone.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            phone.set_reports(reports);
        }
    });
    let started = tokio::time::Instant::now();
    let text = h
        .text(
            "list_crash_reports",
            json!({"app": "trailmix", "wait_seconds": 20}),
        )
        .await;
    writer.await.unwrap();
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.contains("Trailmix-2026-12-06-120000.ips"), "{text}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(old, 3);
}

#[tokio::test(start_paused = true)]
async fn list_crash_reports_gives_up_when_nothing_new_comes() {
    let h = Harness::new(vec![]);
    let started = tokio::time::Instant::now();
    let none = h
        .text(
            "list_crash_reports",
            json!({"app": "Trailmix", "wait_seconds": 1}),
        )
        .await;
    assert_eq!(
        none,
        "No reports for Trailmix on this device. No new report appeared in 1 s."
    );
    assert!(started.elapsed() >= Duration::from_secs(1));
    // Reports that were already there are listed, with a line saying none is new.
    let old = h
        .text(
            "list_crash_reports",
            json!({"app": "NotesDemo", "wait_seconds": 1}),
        )
        .await;
    assert!(
        old.starts_with("No new report appeared in 1 s. These were already there:\nid | kind"),
        "{old}"
    );
    assert_eq!(old.lines().count(), 5, "{old}");
}

async fn phone_reports(phone: &tether_core::testing::FakeSession) -> Vec<DiagnosticReport> {
    use tether_core::device::DeviceSession;
    phone.diagnostic_reports().await.unwrap()
}

#[tokio::test]
async fn reports_are_listed_and_a_raw_one_is_cut_with_a_note() {
    let h = Harness::new(vec![]);
    let list = h.text("list_crash_reports", json!({})).await;
    assert_eq!(
        list.lines().count(),
        5,
        "header, three reports and how to read the newest: {list}"
    );
    assert!(
        list.ends_with("list_crash_reports with wait_seconds waits for its report."),
        "{list}"
    );
    let hangs = h.text("list_crash_reports", json!({"kind": "hang"})).await;
    assert_eq!(hangs.lines().count(), 2, "{hangs}");

    let id = "NotesDemo-2026-12-03-101500.ips";
    let big = format!("{{\"app_name\":\"NotesDemo\"}}\n{}", "z".repeat(100 * 1024));
    h.phone().set_report_data(big.into_bytes());
    let text = h
        .text("read_crash_report", json!({"id": id, "raw": true}))
        .await;
    let summary_at = text.find("NotesDemo").expect("summary first");
    let raw_at = text.find("Raw report:").expect("raw part");
    assert!(summary_at < raw_at, "the summary comes before the raw text");
    assert!(
        text.contains("… cut at 64 KB of 101 KB."),
        "{}",
        &text[text.len() - 80..]
    );
    assert!(text.len() < 64 * 1024 + 2048, "{} bytes", text.len());

    let without_raw = h.text("read_crash_report", json!({"id": id})).await;
    assert!(!without_raw.contains("Raw report:") && without_raw.len() < 4096);
    let missing = failure(h.call("read_crash_report", json!({"id": "nope.ips"})).await);
    assert!(!missing.is_empty());
}

// MARK: describe_ui interactive_only

fn simulator_screen() -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
        .label("Settings")
        .children(vec![
            UiElement::new("Heading", Rect::new(24.0, 80.0, 200.0, 34.0)).label("General"),
            UiElement::new("Group", Rect::new(24.0, 200.0, 354.0, 44.0))
                .label("Notifications")
                .traits(&["button"]),
            UiElement::new("TextArea", Rect::new(24.0, 260.0, 354.0, 120.0)).label("Notes"),
            UiElement::new("Row", Rect::new(0.0, 400.0, 402.0, 44.0)).label("Privacy"),
            UiElement::new("StaticText", Rect::new(24.0, 460.0, 300.0, 20.0)).label("Version 1.0"),
        ])
}

#[tokio::test]
async fn interactive_only_lists_the_controls_a_simulator_reports() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(simulator_screen());
    let full = h.text("describe_ui", json!({})).await;
    assert!(full.contains("Notifications"), "{full}");
    let text = h
        .text("describe_ui", json!({"interactive_only": true}))
        .await;
    for expected in ["Notifications", "Notes", "Privacy"] {
        assert!(text.contains(expected), "{expected} missing from\n{text}");
    }
    assert!(
        !text.contains("Version") && !text.contains("General"),
        "{text}"
    );
}

// MARK: type_text

fn form(focused: bool) -> UiElement {
    let field = UiElement::new("TextField", Rect::new(24.0, 200.0, 354.0, 44.0))
        .label("Email")
        .value("")
        .identifier("email-field");
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
        .label("Notes Demo")
        .children(vec![
            if focused {
                field.traits(&["focused"])
            } else {
                field
            },
            UiElement::new("Button", Rect::new(24.0, 270.0, 354.0, 50.0)).label("Sign In"),
        ])
}

#[tokio::test]
async fn type_text_names_the_field_a_device_says_is_focused() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(true));
    let text = h.text("type_text", json!({"text": "hello"})).await;
    assert_eq!(text, "Typed \"hello\" into TextField \"Email\".");
    let submitted = h
        .text("type_text", json!({"text": "!", "submit": true}))
        .await;
    assert_eq!(
        submitted,
        "Typed \"!\" into TextField \"Email\". Pressed Return."
    );
}

#[tokio::test]
async fn type_text_hides_what_may_have_gone_into_a_password_field() {
    let h = Harness::new(vec![]);
    let form = |focused: Option<&str>| {
        let field = |role: &str, label: &str, y: f64| {
            let field = UiElement::new(role, Rect::new(24.0, y, 354.0, 44.0)).label(label);
            if focused == Some(label) {
                field.traits(&["focused"])
            } else {
                field
            }
        };
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            field("TextField", "Email", 200.0),
            field("SecureTextField", "Password", 270.0),
        ])
    };
    h.phone().set_ui_tree(form(Some("Password")));
    let text = h.text("type_text", json!({"text": "hunter2"})).await;
    assert_eq!(text, "Typed hidden text into SecureTextField \"Password\".");

    // The device does not say which field took the text, and it may be the password's.
    h.phone().set_ui_tree(form(None));
    let text = h.text("type_text", json!({"text": "hunter2"})).await;
    assert!(
        text.starts_with("Sent the keystrokes for hidden text, but no field's value changed"),
        "{text}"
    );

    h.phone().set_ui_tree(form(Some("Email")));
    let text = h.text("type_text", json!({"text": "ada"})).await;
    assert_eq!(text, "Typed \"ada\" into TextField \"Email\".");
}

#[tokio::test]
async fn type_text_confirms_from_the_screen_when_the_device_cannot_report_focus() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(false));
    h.phone().set_hidden_focus(Some("email-field"));
    let text = h.text("type_text", json!({"text": "me@example.com"})).await;
    assert_eq!(
        text,
        "Typed \"me@example.com\": TextField \"Email\" now holds \"me@example.com\"."
    );
}

#[tokio::test]
async fn type_text_can_empty_the_field_first() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(true));
    let text = h
        .text("type_text", json!({"text": "hi", "clear": true}))
        .await;
    assert_eq!(
        text,
        "Cleared the field first. Typed \"hi\" into TextField \"Email\"."
    );
    let downs: Vec<HidKey> = h
        .phone()
        .events()
        .iter()
        .filter_map(|e| match e {
            FakeEvent::Key(key, KeyPhase::Down) => Some(*key),
            _ => None,
        })
        .collect();
    // Command-A and Delete, then the two letters.
    assert_eq!(
        downs,
        vec![
            HidKey::LEFT_COMMAND,
            HidKey(0x04),
            HidKey::DELETE_BACKWARD,
            HidKey(0x0b),
            HidKey(0x0c)
        ]
    );
    let only_clear = h
        .text("type_text", json!({"text": "", "clear": true}))
        .await;
    assert_eq!(only_clear, "Cleared TextField \"Email\".");
    let without = Harness::new(vec![]);
    without.phone().set_ui_tree(form(true));
    without.text("type_text", json!({"text": "a"})).await;
    assert!(
        !without
            .phone()
            .events()
            .contains(&FakeEvent::Key(HidKey::DELETE_BACKWARD, KeyPhase::Down))
    );
}

#[tokio::test]
async fn type_text_does_not_claim_success_when_nothing_changed() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(false));
    let text = h.text("type_text", json!({"text": "hello"})).await;
    assert!(
        text.starts_with("Sent the keystrokes for \"hello\", but no field's value changed"),
        "{text}"
    );
    assert!(
        text.contains("cannot report which element has keyboard focus"),
        "{text}"
    );
    assert!(text.contains("may not have been typed"), "{text}");
    assert!(!text.starts_with("Typed"), "{text}");
}

#[tokio::test]
async fn type_text_reports_a_device_that_refuses_unfocused_typing() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(false));
    h.phone().set_refuse_unfocused(true);
    let message = failure(h.call("type_text", json!({"text": "hello"})).await);
    assert_eq!(
        message,
        "Nothing has keyboard focus. Tap a text field first."
    );
    h.phone().set_ui_tree(form(true));
    assert!(
        h.text("type_text", json!({"text": "ok"}))
            .await
            .starts_with("Typed \"ok\" into")
    );
}

// MARK: wait_for

#[tokio::test]
async fn wait_for_matches_a_value_like_a_label() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("TextField", Rect::new(24.0, 200.0, 354.0, 44.0))
                .label("Name")
                .value("Café Olé"),
        ]),
    );
    // Exact, ignoring case and accents.
    let exact = h
        .text("wait_for", json!({"value": "cafe ole", "timeout_ms": 200}))
        .await;
    assert!(
        exact.starts_with("Element with value \"cafe ole\" appeared after"),
        "{exact}"
    );
    // A substring, when nothing matches exactly.
    h.text("wait_for", json!({"value": "olé", "timeout_ms": 200}))
        .await;
    let missing = failure(
        h.call("wait_for", json!({"value": "zzz", "timeout_ms": 100}))
            .await,
    );
    assert_eq!(
        missing,
        "Timed out after 100 ms waiting for the element with value \"zzz\" to appear."
    );
    // Gone: nothing holds that value any more.
    h.text(
        "wait_for",
        json!({"value": "zzz", "gone": true, "timeout_ms": 100}),
    )
    .await;
}

#[tokio::test]
async fn wait_for_matches_a_role() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(false));
    for role in ["Button", "button", "AXButton"] {
        let text = h
            .text("wait_for", json!({"role": role, "timeout_ms": 200}))
            .await;
        assert!(text.contains("Element with role"), "{text}");
    }
    let missing = failure(
        h.call("wait_for", json!({"role": "Switch", "timeout_ms": 100}))
            .await,
    );
    assert_eq!(
        missing,
        "Timed out after 100 ms waiting for the element with role \"Switch\" to appear."
    );
    h.text(
        "wait_for",
        json!({"role": "Switch", "gone": true, "timeout_ms": 100}),
    )
    .await;
}

#[tokio::test]
async fn wait_for_accepts_individual_and_combined_filters_but_requires_a_selector() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(form(false));
    h.text("wait_for", json!({"label": "sign in", "timeout_ms": 100}))
        .await;
    h.text(
        "wait_for",
        json!({"identifier": "EMAIL-FIELD", "timeout_ms": 100}),
    )
    .await;
    let expected = "wait_for: give a label, identifier, value, role or state.";
    assert_eq!(invalid(h.call("wait_for", json!({})).await), expected);
    h.text(
        "wait_for",
        json!({"label":"Sign In","role":"Button","state":"enabled","timeout_ms":0}),
    )
    .await;
    let missing = h
        .call(
            "wait_for",
            json!({"value":"a","identifier":"b","timeout_ms":0}),
        )
        .await;
    assert!(matches!(missing, Err(ToolFailure::Failed(_))));
    let schema = Tool::WaitFor.input_schema();
    for key in [
        "label",
        "identifier",
        "value",
        "role",
        "state",
        "timeout_ms",
        "gone",
    ] {
        assert!(schema["properties"][key].is_object(), "{key}");
    }
}

// MARK: An emulator's battery, network link and cellular radio

/// The fake as an Android emulator: it reports a battery, a network link and a cellular radio,
/// so it can change them.
fn emulator(h: &Harness) {
    h.phone().set_settings(DeviceSettingsState {
        battery_level: Some(100),
        charger: Some(Charger::Ac),
        battery_status: Some(BatteryStatus::Charging),
        battery_health: Some(BatteryHealth::Good),
        network_speed: Some(NetworkSpeed::new(0.0, 0.0)),
        network_latency: Some(NetworkLatency::new(0, 0)),
        cellular_data: Some(CellularState::Home),
        cellular_voice: Some(CellularState::Home),
        signal_strength: Some(4),
        ..h.phone().settings_now()
    });
}

#[tokio::test]
async fn an_emulator_s_battery_is_read_and_set() {
    let h = Harness::new(vec![]);
    emulator(&h);
    let text = h.text("get_device_settings", json!({})).await;
    for line in [
        "battery_level: 100%",
        "charger: ac",
        "battery_status: charging",
        "battery_health: good",
        "network_speed: full",
        "network_latency: none",
    ] {
        assert!(text.contains(&format!("\n{line}\n")), "{line}: {text}");
    }
    assert!(!text.contains("Only an Android emulator"), "{text}");

    for (arguments, reported) in [
        (
            json!({"setting": "battery_level", "value": "15%"}),
            "battery_level: 15%",
        ),
        (
            json!({"setting": "charger", "value": "none"}),
            "charger: none",
        ),
        (
            json!({"setting": "battery_status", "value": "discharging"}),
            "battery_status: discharging",
        ),
        (
            json!({"setting": "battery_health", "value": "overheat"}),
            "battery_health: overheat",
        ),
    ] {
        let text = h.text("set_device_setting", arguments).await;
        assert!(
            text.contains(&format!("The device reports {reported}.")),
            "{text}"
        );
    }
    let now = h.phone().settings_now();
    assert_eq!(now.battery_level, Some(15));
    assert_eq!(now.charger, Some(Charger::None));
    assert_eq!(now.battery_status, Some(BatteryStatus::Discharging));
    assert_eq!(now.battery_health, Some(BatteryHealth::Overheat));
}

#[tokio::test]
async fn an_emulator_s_network_link_is_shaped_and_said_to_differ_from_capture() {
    let h = Harness::new(vec![]);
    emulator(&h);
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "network_speed", "value": "edge"}),
        )
        .await;
    assert!(
        text.contains("The device reports network_speed: edge."),
        "{text}"
    );
    assert!(text.contains("network_set_conditions slows only"), "{text}");
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "network_latency", "value": "100:300"}),
        )
        .await;
    assert!(
        text.contains("The device reports network_latency: 100:300 ms."),
        "{text}"
    );
    let json_text = h
        .text("get_device_settings", json!({"format": "json"}))
        .await;
    let value: Value = serde_json::from_str(&json_text).unwrap();
    let settings = &value["settings"];
    assert_eq!(
        settings["network_speed"]["value"],
        json!({"preset": "edge", "upload_kbps": 473.6, "download_kbps": 473.6})
    );
    assert_eq!(
        settings["network_latency"]["value"],
        json!({"preset": null, "minimum_ms": 100, "maximum_ms": 300})
    );
    assert_eq!(
        settings["network_latency"]["choices"],
        json!(["none", "umts", "edge", "gsm"])
    );
    assert_eq!(settings["battery_level"]["value"], json!(100));
    assert_eq!(settings["charger"]["choices"], json!(["none", "ac"]));
    assert_eq!(settings["charger"]["supported"], json!(true));
}

#[tokio::test]
async fn an_emulator_s_cellular_radio_is_read_and_set() {
    let h = Harness::new(vec![]);
    emulator(&h);
    let text = h.text("get_device_settings", json!({})).await;
    for line in [
        "cellular_data: home",
        "cellular_voice: home",
        "signal_strength: 4",
    ] {
        assert!(text.contains(&format!("\n{line}\n")), "{line}: {text}");
    }

    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "cellular_data", "value": "Roaming"}),
        )
        .await;
    assert!(
        text.contains("The device reports cellular_data: roaming."),
        "{text}"
    );
    assert!(text.contains("may still show home service"), "{text}");
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "cellular_voice", "value": "denied"}),
        )
        .await;
    assert!(
        text.contains("The device reports cellular_voice: denied."),
        "{text}"
    );
    assert!(text.contains("no service for data and voice"), "{text}");

    // A new strength is not on the device yet, so the answer says so instead of reading back.
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "signal_strength", "value": "2"}),
        )
        .await;
    assert!(text.starts_with("Set signal_strength to 2 on "), "{text}");
    assert!(text.contains("half a minute"), "{text}");
    assert!(!text.contains("The device reports"), "{text}");

    let now = h.phone().settings_now();
    assert_eq!(now.cellular_data, Some(CellularState::Roaming));
    assert_eq!(now.cellular_voice, Some(CellularState::Denied));
    assert_eq!(now.signal_strength, Some(2));

    let json_text = h
        .text("get_device_settings", json!({"format": "json"}))
        .await;
    let value: Value = serde_json::from_str(&json_text).unwrap();
    let settings = &value["settings"];
    assert_eq!(settings["cellular_data"]["value"], json!("roaming"));
    assert_eq!(
        settings["cellular_voice"]["choices"],
        json!(["home", "roaming", "searching", "denied", "off"])
    );
    assert_eq!(settings["signal_strength"]["value"], json!(2));
    assert_eq!(settings["signal_strength"]["supported"], json!(true));

    let sent = changes(&h).len();
    for arguments in [
        json!({"setting": "signal_strength", "value": 5}),
        json!({"setting": "signal_strength", "value": -1}),
        json!({"setting": "signal_strength", "value": 2.5}),
        json!({"setting": "cellular_data", "value": "unregistered"}),
        json!({"setting": "cellular_voice", "value": true}),
    ] {
        invalid(h.call("set_device_setting", arguments).await);
    }
    assert_eq!(changes(&h).len(), sent);
}

#[tokio::test]
async fn a_simulator_cannot_change_the_emulator_s_battery() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call(
            "set_device_setting",
            json!({"setting": "battery_level", "value": 50}),
        )
        .await,
    );
    assert!(
        message.contains(" cannot change battery_level: Only an Android emulator has an emulated battery, network link and cellular radio. It can change: appearance,"),
        "{message}"
    );
    let json_text = h
        .text("get_device_settings", json!({"format": "json"}))
        .await;
    let value: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(
        value["settings"]["network_speed"]["supported"],
        json!(false)
    );
    assert_eq!(value["settings"]["network_speed"]["value"], Value::Null);
    assert!(changes(&h).is_empty());
}

// MARK: Airplane mode

/// The fake as an Android device whose airplane mode is off.
fn online(h: &Harness, wifi_on_in_airplane_mode: bool) {
    h.phone().set_settings(DeviceSettingsState {
        airplane_mode: Some(false),
        wifi_on_in_airplane_mode,
        ..h.phone().settings_now()
    });
}

#[tokio::test]
async fn airplane_mode_is_set_read_back_and_said_to_stay_on() {
    let h = Harness::new(vec![]);
    online(&h, false);
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "airplane_mode", "value": true}),
        )
        .await;
    assert!(
        text.contains("The device reports airplane_mode: on."),
        "{text}"
    );
    assert!(text.contains("stays on through a restart"), "{text}");
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "airplane_mode", "value": "off"}),
        )
        .await;
    assert!(
        text.ends_with("The device reports airplane_mode: off."),
        "{text}"
    );
}

#[tokio::test]
async fn wi_fi_left_on_in_airplane_mode_is_not_called_offline() {
    let h = Harness::new(vec![]);
    online(&h, true);
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "airplane_mode", "value": true}),
        )
        .await;
    assert!(text.contains("it is still on the network"), "{text}");
    assert!(!text.contains("stays on through a restart"), "{text}");
    let text = h.text("get_device_settings", json!({})).await;
    assert!(
        text.contains("airplane_mode: on (but Wi-Fi is on, so the device is still on the network)"),
        "{text}"
    );
    let json_text = h
        .text("get_device_settings", json!({"format": "json"}))
        .await;
    let value: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(value["wifiOnInAirplaneMode"], json!(true));
    assert_eq!(value["settings"]["airplane_mode"]["value"], json!(true));
}

#[tokio::test]
async fn a_device_without_airplane_mode_says_why_and_is_not_asked() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call(
            "set_device_setting",
            json!({"setting": "airplane_mode", "value": true}),
        )
        .await,
    );
    assert!(
        message.contains("Only an Android device has airplane mode to set."),
        "{message}"
    );
    assert!(changes(&h).is_empty(), "the device was not asked");
}
