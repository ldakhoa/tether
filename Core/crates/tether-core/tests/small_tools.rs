//! `rotate`, `go_back`, `hide_keyboard`, the name and environment of `launch_app`, `running_only`
//! of `list_apps`, `create_simulator` and `delete_simulator`, against the scripted host.

mod common;

use common::*;
use serde_json::{Value, json};
use tether_core::device::DeviceSession;
use tether_core::host::ApprovalDecision;
use tether_core::model::*;
use tether_core::orientation::DeviceOrientation;
use tether_core::testing::{
    FAKE_NO_SYSTEM_IMAGE, FakeAndroid, FakeEvent, FakeSession, sample_apps, sample_devices,
};
use tether_core::tools::{Tool, ToolFailure, ToolOutput};

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn denied(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Denied(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn invalid(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Invalid(message)) => message,
        other => panic!("expected invalid params, got {other:?}"),
    }
}

/// The sample devices plus an Android emulator and an Apple TV simulator, both booted.
fn with_android_and_tv(h: &Harness) {
    let mut devices = sample_devices("fake");
    let mut android = devices[0].clone();
    android.id = "FAKE-ANDROID".into();
    android.name = "Fake Pixel".into();
    android.kind = DeviceKind::Emulator;
    android.platform = DevicePlatform::Android;
    android.os_version = "16".into();
    android.model_name = "Pixel 9".into();
    let mut tv = devices[0].clone();
    tv.id = "FAKE-TV".into();
    tv.name = "Fake TV".into();
    tv.platform = DevicePlatform::TvOs;
    tv.model_name = "Apple TV 4K".into();
    let mut watch = devices[0].clone();
    watch.id = "FAKE-WATCH".into();
    watch.name = "Fake Watch".into();
    watch.platform = DevicePlatform::WatchOs;
    watch.model_name = "Apple Watch Ultra 2".into();
    devices.extend([android, tv, watch]);
    h.backend.set_devices(devices);
}

fn session(h: &Harness, id: &str) -> std::sync::Arc<FakeSession> {
    h.backend.fake_session(id).unwrap()
}

fn summaries(h: &Harness) -> Vec<String> {
    h.feed.finished().into_iter().map(|a| a.summary).collect()
}

fn button(label: &str, identifier: Option<&str>, frame: Rect) -> UiElement {
    let element = UiElement::new("Button", frame).label(label);
    match identifier {
        Some(id) => element.identifier(id),
        None => element,
    }
}

fn screen(children: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
}

fn keyboard_keys(action: Option<&str>) -> Vec<UiElement> {
    let mut keys: Vec<UiElement> = "qwertyuiopasdfghjklzxcvbnm"
        .chars()
        .enumerate()
        .map(|(i, c)| {
            button(
                &c.to_string(),
                None,
                Rect::new(
                    4.0 + 39.0 * (i % 10) as f64,
                    590.0 + 54.0 * (i / 10) as f64,
                    39.0,
                    54.0,
                ),
            )
        })
        .collect();
    keys.push(button(
        "delete",
        Some("delete"),
        Rect::new(348.0, 698.0, 51.0, 54.0),
    ));
    keys.push(button(
        "",
        Some("space"),
        Rect::new(103.0, 752.0, 187.0, 54.0),
    ));
    if let Some(name) = action {
        keys.push(button(
            name,
            Some(name),
            Rect::new(330.0, 752.0, 69.0, 54.0),
        ));
    }
    keys
}

// MARK: rotate

#[tokio::test]
async fn rotate_turns_the_device_and_says_where_it_ended() {
    let h = Harness::new(vec![]);
    let text = h
        .text("rotate", json!({"orientation": "landscape_left"}))
        .await;
    assert!(
        text.starts_with("Rotated Fake iPhone from portrait to landscape_left."),
        "{text}"
    );
    assert_eq!(h.phone().orientation(), DeviceOrientation::LandscapeLeft);
    assert_eq!(
        h.phone().events(),
        vec![FakeEvent::Rotate(DeviceOrientation::LandscapeLeft)]
    );
    assert_eq!(summaries(&h), ["Rotate to landscape left"]);
}

#[tokio::test]
async fn left_and_right_turn_a_quarter_from_where_the_device_is() {
    let h = Harness::new(vec![]);
    for (word, ended) in [
        ("left", "landscape_left"),
        ("left", "portrait_upside_down"),
        ("right", "landscape_left"),
        ("right", "portrait"),
    ] {
        let text = h.text("rotate", json!({"orientation": word})).await;
        assert!(text.contains(&format!(" to {ended}.")), "{word}: {text}");
    }
    assert_eq!(h.phone().orientation(), DeviceOrientation::Portrait);
}

#[tokio::test]
async fn rotating_to_where_it_is_changes_nothing() {
    let h = Harness::new(vec![]);
    let text = h.text("rotate", json!({"orientation": "portrait"})).await;
    assert_eq!(text, "Fake iPhone is already portrait; nothing changed.");
    assert!(h.phone().events().is_empty());
}

#[tokio::test(start_paused = true)]
async fn confirmed_rotation_waits_for_the_report_without_turning_twice() {
    use DeviceOrientation::{LandscapeLeft, LandscapeRight, Portrait};
    let harness = Harness::new(vec![]);
    let phone = harness.phone();
    phone.report_orientations_first(vec![Portrait, Portrait, LandscapeRight]);
    let start = tokio::time::Instant::now();
    let response = harness
        .text("rotate", json!({"orientation":"left", "timeout_ms":500}))
        .await;
    assert!(start.elapsed() >= std::time::Duration::from_millis(200));
    assert_eq!(
        serde_json::from_str::<Value>(&response).unwrap(),
        json!({"before":"portrait", "orientation":"landscape_left"})
    );
    let repeated = harness
        .text(
            "rotate",
            json!({"orientation":"landscape_left", "timeout_ms":1}),
        )
        .await;
    assert_eq!(
        serde_json::from_str::<Value>(&repeated).unwrap(),
        json!({"before":"landscape_left", "orientation":"landscape_left"})
    );
    assert_eq!(phone.events(), vec![FakeEvent::Rotate(LandscapeLeft)]);
}

#[tokio::test(start_paused = true)]
async fn unconfirmed_rotation_times_out_or_cancels_without_resending() {
    use DeviceOrientation::{LandscapeRight, Portrait};
    for cancel in [false, true] {
        let harness = Harness::new(vec![]);
        let phone = harness.phone();
        phone.report_orientations_first(vec![Portrait; 12]);
        let token = tokio_util::sync::CancellationToken::new();
        let turn = tether_core::device::with_cancellation(
            token.clone(),
            harness.call("rotate", json!({"orientation":"right","timeout_ms":250})),
        );
        let cancel_if_needed = async {
            if cancel {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                token.cancel();
            }
        };
        let (result, ()) = tokio::join!(turn, cancel_if_needed);
        if cancel {
            assert!(matches!(result, Err(ToolFailure::Cancelled)));
        } else {
            assert!(failure(result).contains("did not confirm landscape_right"));
        }
        assert_eq!(phone.events(), vec![FakeEvent::Rotate(LandscapeRight)]);
    }
}

#[tokio::test]
async fn invalid_rotation_waits_are_rejected_before_touching_the_device() {
    let harness = Harness::new(vec![]);
    for timeout in [json!(0), json!(-1), json!(0.1), json!(600001), json!(true)] {
        let result = harness
            .call(
                "rotate",
                json!({"orientation":"left", "timeout_ms":timeout}),
            )
            .await;
        assert!(invalid(result).contains("timeout_ms"));
    }
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn a_device_that_cannot_turn_says_so() {
    let h = Harness::new(vec![]);
    h.phone().set_rotation_supported(false);
    let message = failure(h.call("rotate", json!({"orientation": "left"})).await);
    assert_eq!(
        message,
        "Fake iPhone does not support rotation through the current connection. On a real device, turn it by hand, or ask the person with request_user."
    );
}

#[tokio::test]
async fn after_a_turn_taps_land_where_the_turned_screen_shows_them() {
    let h = Harness::new(vec![]);
    h.text("rotate", json!({"orientation": "landscape_left"}))
        .await;
    h.phone().clear_events();
    // The upright picture is 874 wide, so (800, 100) is a point only a turned screen has.
    h.text("tap", json!({"x": 800, "y": 100})).await;
    let touches = h.phone().touches();
    assert!(!touches.is_empty());
    for (_, at) in touches {
        assert!(at.x <= 402.0 && at.y <= 874.0, "{at:?} is not native");
    }
}

// MARK: go_back

#[tokio::test]
async fn go_back_taps_the_navigation_bars_back_button() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![
        button(
            "Settings",
            Some("BackButton"),
            Rect::new(16.0, 62.0, 44.0, 44.0),
        ),
        button("Back", None, Rect::new(34.0, 792.0, 48.0, 48.0)),
    ]));
    let text = h.text("go_back", json!({})).await;
    assert_eq!(
        text,
        "Tapped the navigation bar's back button \"Settings\" on Fake iPhone. Check the screen to see where you are."
    );
    let touches = h.phone().touches();
    assert!(
        touches.iter().all(|(_, at)| at.x == 38.0 && at.y == 84.0),
        "{touches:?}"
    );
    assert_eq!(summaries(&h), ["Go back with the navigation bar's button"]);
}

#[tokio::test]
async fn go_back_without_a_back_button_swipes_in_from_the_left_edge() {
    let h = Harness::new(vec![]);
    // With no app in front there is nothing to go back from, and no swipe.
    let refused = h.call("go_back", json!({})).await.unwrap_err().to_string();
    assert!(
        refused.starts_with("No app is in front on Fake iPhone"),
        "{refused}"
    );
    assert!(h.phone().touches().is_empty());
    h.text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    let text = h.text("go_back", json!({})).await;
    assert!(
        text.starts_with(
            "The tree shows no navigation bar back button, so swiped in from the left edge of Fake iPhone."
        ),
        "{text}"
    );
    // The fake's screen is the same afterwards, which is what a screen with no way back shows.
    assert!(text.contains("Nothing on screen changed"), "{text}");
    let touches = h.phone().touches();
    let (first, last) = (touches.first().unwrap().1, touches.last().unwrap().1);
    assert!(first.x <= 5.0, "{first:?} starts at the edge");
    assert!(last.x > 200.0, "{last:?} ends well inside");
    assert_eq!(first.y, last.y);
    assert_eq!(
        summaries(&h).last().map(String::as_str),
        Some("Go back with a swipe from the left edge")
    );
}

#[tokio::test]
async fn go_back_presses_the_back_key_on_android_and_menu_on_a_tv() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    let text = h.text("go_back", json!({"device": "FAKE-ANDROID"})).await;
    assert!(
        text.starts_with("Pressed the Back key on Fake Pixel."),
        "{text}"
    );
    let text = h.text("go_back", json!({"device": "FAKE-TV"})).await;
    assert!(
        text.starts_with("Pressed the Menu button on Fake TV."),
        "{text}"
    );
    assert_eq!(
        session(&h, "FAKE-ANDROID").events(),
        vec![FakeEvent::SystemBack]
    );
    assert_eq!(session(&h, "FAKE-TV").events(), vec![FakeEvent::SystemBack]);
}

#[tokio::test]
async fn go_back_on_a_watch_names_the_devices_it_works_on() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    let message = failure(h.call("go_back", json!({"device": "FAKE-WATCH"})).await);
    assert_eq!(
        message,
        "go_back works on Android, Apple TV, iPhone and iPad, and Fake Watch is none of them. Use tap, swipe or press_button there."
    );
}

#[tokio::test]
async fn keyboard_geometry_omits_field_contents_and_only_names_an_unambiguous_submit_area() {
    let host = Harness::new(vec![]);
    let request = json!({"keyboard_only":true,"format":"json"});
    for (key, enabled, duplicate, expected) in [
        ("Search", true, false, true),
        ("Done", true, false, true),
        ("Done", false, false, false),
        ("Done", true, true, false),
        ("Next", true, false, false),
        ("Return", true, false, false),
    ] {
        let mut keys = keyboard_keys(Some(key));
        keys.last_mut().unwrap().is_enabled = enabled;
        if duplicate {
            keys.push(keys.last().unwrap().clone());
        }
        keys.push(
            UiElement::new("SecureTextField", Rect::new(5.0, 40.0, 128.0, 50.0))
                .label("Never share this"),
        );
        host.phone().set_ui_tree(screen(keys));
        let report: Value =
            serde_json::from_str(&host.text("describe_ui", request.clone()).await).unwrap();
        assert_eq!(
            report,
            json!({
                "orientation":"portrait", "screen":[402.0,874.0], "keyboard":[0.0,560.0,402.0,314.0],
                "action":expected.then_some([330.0,752.0,69.0,54.0]),
            })
        );
    }
    host.phone().set_ui_tree(screen(vec![]));
    let report: Value = serde_json::from_str(&host.text("describe_ui", request).await).unwrap();
    assert_eq!(
        report,
        json!({"orientation":"portrait","screen":[402.0,874.0],"keyboard":null,"action":null})
    );
    assert!(host.phone().events().is_empty());
}

#[tokio::test]
async fn keyboard_geometry_never_falls_back_to_reading_the_whole_screen() {
    let host = Harness::new(vec![]);
    for mut arguments in [
        json!({}),
        json!({"format":"text"}),
        json!({"format":"json","refs":true}),
        json!({"format":"json","interactive_only":false}),
        json!({"format":"json","reading_order":true}),
        json!({"format":"json","include_offscreen":true}),
        json!({"format":"json","reach":[]}),
    ] {
        arguments["keyboard_only"] = json!(true);
        assert!(invalid(host.call("describe_ui", arguments).await).contains("keyboard_only"));
    }
    with_android_and_tv(&host);
    let request = json!({"device":"FAKE-TV", "keyboard_only":true, "format":"json"});
    assert!(failure(host.call("describe_ui", request).await).contains("keyboard"));
}

// MARK: hide_keyboard

#[tokio::test]
async fn hide_keyboard_taps_done_and_checks_the_keyboard_is_gone() {
    let h = Harness::new(vec![]);
    let mut keys = keyboard_keys(Some("return"));
    keys.push(button(
        "Done",
        Some("Done"),
        Rect::new(330.0, 545.0, 60.0, 40.0),
    ));
    h.phone().set_ui_tree(screen(keys));
    h.phone().set_tree_after_tap(screen(vec![]));
    let text = h.text("hide_keyboard", json!({})).await;
    assert_eq!(text, "Hid the keyboard of Fake iPhone by tapping its Done.");
    let touches = h.phone().touches();
    assert!(
        touches.iter().all(|(_, at)| at.x == 360.0 && at.y == 565.0),
        "{touches:?}"
    );
    assert_eq!(summaries(&h), ["Hide keyboard"]);
}

#[tokio::test]
async fn hide_keyboard_leaves_a_submitting_keyboard_alone_and_says_why() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(keyboard_keys(Some("Go"))));
    let text = h.text("hide_keyboard", json!({})).await;
    assert!(
        text.starts_with("The keyboard is showing, but it has no key that only closes it: its action key is \"go\""),
        "{text}"
    );
    assert!(h.phone().touches().is_empty(), "nothing was tapped");
    assert_eq!(summaries(&h), ["The keyboard stays up"]);
}

#[tokio::test]
async fn hide_keyboard_says_when_the_keyboard_stays() {
    let h = Harness::new(vec![]);
    // The keyboard is still in the tree after the tap, as in a field of several lines.
    h.phone().set_ui_tree(screen(keyboard_keys(Some("return"))));
    let text = h.text("hide_keyboard", json!({})).await;
    assert!(
        text.starts_with("Tapped the return key of the keyboard on Fake iPhone, but the keyboard is still showing."),
        "{text}"
    );
}

#[tokio::test]
async fn hide_keyboard_without_a_keyboard_changes_nothing() {
    let h = Harness::new(vec![]);
    let text = h.text("hide_keyboard", json!({})).await;
    assert_eq!(
        text,
        "No keyboard is showing on Fake iPhone; nothing changed."
    );
    assert!(h.phone().touches().is_empty());
}

#[tokio::test]
async fn emulator_field_actions_do_not_use_hardware_keys_or_echo_the_value() {
    let harness = Harness::new(vec![]);
    with_android_and_tv(&harness);
    let text = "테스트 👩‍💻";
    let answer = harness
        .text(
            "type_text",
            json!({"device":"FAKE-ANDROID", "text":text, "clear":true}),
        )
        .await;
    assert!(!answer.contains(text));
    let action = json!({"device":"FAKE-ANDROID","key":"ime_action"});
    harness.text("press_key", action).await;
    for device in ["FAKE-TV", "FAKE-IPHONE"] {
        let result = harness
            .call("press_key", json!({"device":device,"key":"ime_action"}))
            .await;
        assert!(result.is_err());
        assert!(session(&harness, device).events().is_empty());
    }
    assert_eq!(
        session(&harness, "FAKE-ANDROID").events(),
        vec![FakeEvent::ReplaceText(text.len()), FakeEvent::ImeAction]
    );
    assert!(!format!("{:?}", harness.feed.finished()).contains(text));
}

#[tokio::test]
async fn android_hides_its_keyboard_itself() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    let pixel = session(&h, "FAKE-ANDROID");
    assert_eq!(
        h.text("hide_keyboard", json!({"device": "FAKE-ANDROID"}))
            .await,
        "No keyboard was showing on Fake Pixel; nothing changed."
    );
    pixel.set_keyboard_up(true);
    assert_eq!(
        h.text("hide_keyboard", json!({"device": "FAKE-ANDROID"}))
            .await,
        "Hid the keyboard of Fake Pixel."
    );
    assert_eq!(pixel.events(), vec![FakeEvent::HideKeyboard]);
}

#[tokio::test]
async fn a_watch_has_no_keyboard_to_hide() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    let message = failure(
        h.call("hide_keyboard", json!({"device": "FAKE-WATCH"}))
            .await,
    );
    assert_eq!(
        message,
        "hide_keyboard cannot tell whether Fake Watch shows a keyboard, or close one."
    );
}

// MARK: toggle_keyboard

#[tokio::test]
async fn toggle_keyboard_shows_and_hides_a_simulators_keyboard() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![]));
    h.phone()
        .set_tree_after_toggle(screen(keyboard_keys(Some("return"))));
    assert_eq!(
        h.text("toggle_keyboard", json!({})).await,
        "Showed the on-screen keyboard of Fake iPhone."
    );
    h.phone().set_tree_after_toggle(screen(vec![]));
    assert_eq!(
        h.text("toggle_keyboard", json!({})).await,
        "Hid the on-screen keyboard of Fake iPhone."
    );
    assert_eq!(
        h.phone().events(),
        vec![FakeEvent::ToggleKeyboard, FakeEvent::ToggleKeyboard]
    );
    assert_eq!(summaries(&h), ["Show keyboard", "Hide keyboard"]);
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn toggle_keyboard_says_when_no_text_field_brings_a_keyboard() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![]));
    assert_eq!(
        h.text("toggle_keyboard", json!({})).await,
        "No on-screen keyboard is showing on Fake iPhone. One appears only while a text field has the focus."
    );
}

#[tokio::test]
async fn toggle_keyboard_is_for_phone_and_tablet_simulators() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    for (udid, name) in [("FAKE-ANDROID", "Fake Pixel"), ("FAKE-WATCH", "Fake Watch")] {
        let message = failure(h.call("toggle_keyboard", json!({"device": udid})).await);
        assert_eq!(
            message,
            format!(
                "toggle_keyboard works on iPhone and iPad simulators only, and {name} is not one. Use hide_keyboard to close a keyboard."
            )
        );
        assert!(session(&h, udid).events().is_empty());
    }
}

// MARK: launch_app

#[tokio::test]
async fn launch_app_finds_an_app_by_its_name_ignoring_case() {
    let h = Harness::new(vec![]);
    let text = h.text("launch_app", json!({"name": " settings "})).await;
    assert_eq!(
        text,
        "Launched Settings (com.apple.Preferences) (pid 4242)."
    );
    let launches = h.phone().launches();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].0, "com.apple.Preferences");
    assert_eq!(summaries(&h), ["Launch settings"]);
}

#[tokio::test]
async fn launch_app_by_bundle_id_still_works() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "launch_app",
            json!({"bundle_id": "com.example.Notes", "arguments": ["-x"], "terminate_running": true}),
        )
        .await;
    assert_eq!(text, "Launched com.example.Notes (pid 4242).");
    let (_, options) = &h.phone().launches()[0];
    assert_eq!(options.arguments, ["-x"]);
    assert!(options.terminate_running);
    assert!(options.environment.is_empty());
}

#[tokio::test]
async fn several_apps_of_one_name_are_listed_and_nothing_launches() {
    let h = Harness::new(vec![]);
    let mut apps = sample_apps();
    apps.push(AppInfo {
        bundle_id: "com.example.Notes2".into(),
        name: "Notes Demo".into(),
        version: None,
        is_system_app: false,
        is_developer_app: true,
        is_removable: true,
        process_id: None,
    });
    h.phone().set_apps(apps);
    let message = failure(h.call("launch_app", json!({"name": "notes demo"})).await);
    assert_eq!(
        message,
        "More than one installed app is named \"notes demo\": Notes Demo (com.example.Notes), Notes Demo (com.example.Notes2). Launch one with its bundle_id."
    );
    assert!(h.phone().launches().is_empty());
}

#[tokio::test]
async fn an_unknown_name_suggests_similar_ones() {
    let h = Harness::new(vec![]);
    let message = failure(h.call("launch_app", json!({"name": "Notes"})).await);
    assert_eq!(
        message,
        "No installed app is named \"Notes\". Similar names: Notes Demo (com.example.Notes)."
    );
    let message = failure(h.call("launch_app", json!({"name": "Zzz"})).await);
    assert_eq!(
        message,
        "No installed app is named \"Zzz\". list_apps shows what is installed."
    );
}

#[tokio::test]
async fn launch_app_needs_exactly_one_of_bundle_id_and_name() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(h.call("launch_app", json!({})).await),
        "launch_app: give \"bundle_id\" or \"name\" of the app."
    );
    assert_eq!(
        invalid(
            h.call(
                "launch_app",
                json!({"bundle_id": "a.b", "name": "Settings"})
            )
            .await
        ),
        "launch_app: give \"bundle_id\" or \"name\", not both."
    );
}

#[tokio::test]
async fn the_environment_reaches_the_launched_process_on_a_simulator() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "launch_app",
            json!({"name": "Notes Demo", "environment": {"API_URL": "http://localhost:8080", "PORT": 8080, "DEBUG": true}}),
        )
        .await;
    assert_eq!(
        text,
        "Launched Notes Demo (com.example.Notes) (pid 4242) with 3 environment variables."
    );
    let (_, options) = &h.phone().launches()[0];
    let mut environment = options.environment.clone();
    environment.sort();
    assert_eq!(
        environment,
        [
            ("API_URL".to_owned(), "http://localhost:8080".to_owned()),
            ("DEBUG".to_owned(), "true".to_owned()),
            ("PORT".to_owned(), "8080".to_owned()),
        ]
    );
}

#[tokio::test]
async fn the_environment_is_refused_beyond_simulators() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    let message = failure(
        h.call(
            "launch_app",
            json!({"device": "FAKE-ANDROID", "bundle_id": "com.example.Notes", "environment": {"A": "1"}}),
        )
        .await,
    );
    assert_eq!(
        message,
        "launch_app's environment works on simulators only, and Fake Pixel is not one. Launch without it, or pass what the app needs as arguments."
    );
    assert!(session(&h, "FAKE-ANDROID").launches().is_empty());
}

#[tokio::test]
async fn a_malformed_environment_is_refused_before_anything_launches() {
    let h = Harness::new(vec![]);
    for (environment, expected) in [
        (
            json!(["A=1"]),
            "launch_app: \"environment\" must be an object of variable names to text values.",
        ),
        (
            json!({"A": {"nested": 1}}),
            "launch_app: \"environment\" must be an object of variable names to text values.",
        ),
        (
            json!({"A=B": "1"}),
            "launch_app: \"environment\" has the variable name \"A=B\", which is not a valid name.",
        ),
        (
            json!({"": "1"}),
            "launch_app: \"environment\" has the variable name \"\", which is not a valid name.",
        ),
    ] {
        assert_eq!(
            invalid(
                h.call(
                    "launch_app",
                    json!({"bundle_id": "com.example.Notes", "environment": environment})
                )
                .await
            ),
            expected
        );
    }
    assert!(h.phone().launches().is_empty());
}

// MARK: list_apps

#[tokio::test]
async fn list_apps_filters_system_apps_as_before() {
    let h = Harness::new(vec![]);
    let user = h.text("list_apps", json!({})).await;
    assert_eq!(user, "Notes Demo (com.example.Notes) 1.2");
    let all = h.text("list_apps", json!({"include_system": true})).await;
    assert_eq!(
        all,
        "Notes Demo (com.example.Notes) 1.2\nSafari (com.apple.mobilesafari) 26.3 [system]\nSettings (com.apple.Preferences) 26.3 [system]"
            .split('\n')
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The browser page's list scopes (Developer, Removable, Apple) are made from these.
#[tokio::test]
async fn list_apps_json_says_which_apps_are_a_developers_and_can_be_removed() {
    let h = Harness::new(vec![]);
    let mut apps = sample_apps();
    // An app that ships with the OS and can still be uninstalled.
    apps.push(AppInfo {
        bundle_id: "com.apple.Journal".into(),
        name: "Journal".into(),
        version: None,
        is_system_app: true,
        is_developer_app: false,
        is_removable: true,
        process_id: None,
    });
    h.phone().set_apps(apps);
    let text = h
        .text(
            "list_apps",
            json!({"include_system": true, "format": "json"}),
        )
        .await;
    let listed: serde_json::Value = serde_json::from_str(&text).unwrap();
    let flags: Vec<(&str, bool, bool, bool)> = listed["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| {
            (
                app["bundleId"].as_str().unwrap(),
                app["system"].as_bool().unwrap(),
                app["developer"].as_bool().unwrap(),
                app["removable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        flags,
        [
            ("com.apple.Journal", true, false, true),
            ("com.example.Notes", false, true, true),
            ("com.apple.mobilesafari", true, false, false),
            ("com.apple.Preferences", true, false, false),
        ]
    );
}

#[tokio::test]
async fn running_only_lists_the_running_apps_system_ones_included() {
    let h = Harness::new(vec![]);
    h.phone()
        .set_running_apps(Some(vec!["com.apple.Preferences", "com.example.Notes"]));
    let text = h.text("list_apps", json!({"running_only": true})).await;
    assert_eq!(
        text,
        "Notes Demo (com.example.Notes) 1.2 [running]\nSettings (com.apple.Preferences) 26.3 [system] [running]"
    );
    h.phone().set_running_apps(Some(vec![]));
    assert_eq!(
        h.text("list_apps", json!({"running_only": true})).await,
        "No app is running."
    );
}

#[tokio::test]
async fn running_only_says_when_the_device_cannot_tell() {
    let h = Harness::new(vec![]);
    h.phone().set_running_apps(None);
    let message = failure(h.call("list_apps", json!({"running_only": true})).await);
    assert_eq!(
        message,
        "Fake iPhone cannot tell which apps are running, so running_only does not work there. list_apps without it shows what is installed."
    );
    // The plain list still works there.
    assert!(h.text("list_apps", json!({})).await.contains("Notes Demo"));
}

// MARK: create_simulator and delete_simulator

#[tokio::test]
async fn create_simulator_makes_a_shut_down_simulator_without_asking() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "create_simulator",
            json!({"name": " TetherTest-Created-A ", "model": "iPhone 17 Pro", "os_version": "26.3"}),
        )
        .await;
    assert_eq!(
        text,
        "Created the simulator \"TetherTest-Created-A\" (iPhone 17 Pro on iOS 26.3), id FAKE-CREATED-1. It is shut down; boot_device starts it."
    );
    assert_eq!(
        h.backend.created(),
        [(
            "TetherTest-Created-A".to_owned(),
            "iPhone 17 Pro".to_owned(),
            Some("26.3".to_owned())
        )]
    );
    assert!(h.approvals.asked_titles().is_empty());
    let devices = h.text("list_devices", json!({})).await;
    assert!(devices.contains("TetherTest-Created-A"), "{devices}");
    assert_eq!(summaries(&h)[0], "Create simulator TetherTest-Created-A");
    // The new simulator is not booted: `boot_device` is a separate step.
    let created = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .find(|d| d.id == "FAKE-CREATED-1")
        .unwrap();
    assert_eq!(created.state, DeviceState::Shutdown);
}

#[tokio::test]
async fn list_simulator_models_reads_the_catalog_without_a_device_or_a_question() {
    let h = Harness::new(vec![]);
    let text = h.text("list_simulator_models", json!({})).await;
    assert!(
        text.starts_with("Simulator device types that can be created here"),
        "{text}"
    );
    assert!(
        text.contains("\n\niOS\n- iPhone 18 Pro: 27.0\n- iPhone 17: 27.0, 26.3"),
        "{text}"
    );
    assert!(
        text.contains("\n\niPadOS\n- iPad Pro 13-inch (M5): 27.0"),
        "{text}"
    );
    let json: serde_json::Value = serde_json::from_str(
        &h.text("list_simulator_models", json!({"format": "json"}))
            .await,
    )
    .unwrap();
    assert_eq!(json["models"].as_array().unwrap().len(), 3);
    assert_eq!(json["models"][2]["platform"], "iPadOS");
    assert_eq!(
        json["runtimes"][1],
        json!({"id": "com.apple.CoreSimulator.SimRuntime.iOS-26-3", "name": "iOS 26.3", "platform": "iOS", "version": "26.3"})
    );
    assert!(h.approvals.asked_titles().is_empty());
    let flags = Tool::ListSimulatorModels.annotations();
    assert!(flags.read_only);
    assert!(!Tool::ListSimulatorModels.needs_approval());
    assert!(!Tool::ListSimulatorModels.is_serialized());
    assert!(
        Tool::CreateSimulator
            .description()
            .contains("list_simulator_models")
    );
}

#[tokio::test]
async fn list_simulator_models_says_nothing_of_android_without_an_sdk() {
    let h = Harness::new(vec![]);
    let text = h.text("list_simulator_models", json!({})).await;
    assert!(!text.contains("Android"), "{text}");
    let json: serde_json::Value = serde_json::from_str(
        &h.text("list_simulator_models", json!({"format": "json"}))
            .await,
    )
    .unwrap();
    assert_eq!(json["unavailable"], json!([]));
    assert!(
        json["models"]
            .as_array()
            .unwrap()
            .iter()
            .all(|model| model["platform"] != "android" && model.get("hardware").is_none())
    );
}

#[tokio::test]
async fn list_simulator_models_lists_android_profiles_and_system_images() {
    let h = Harness::new(vec![]);
    h.backend.set_android(FakeAndroid::SystemImages);
    let text = h.text("list_simulator_models", json!({})).await;
    assert!(
        text.contains(
            "\n\nAndroid\nAndroid emulators: pass a profile as model and a system image id as os_version.\n- Pixel 9 (1080 × 2424, 420 dpi)\n- Tablet (1600 × 2560, 320 dpi)\n- system image system-images/android-36/google_apis/arm64-v8a/: Android 16 (API 36) · Google APIs"
        ),
        "{text}"
    );
    let json: serde_json::Value = serde_json::from_str(
        &h.text("list_simulator_models", json!({"format": "json"}))
            .await,
    )
    .unwrap();
    let pixel = &json["models"][3];
    assert_eq!(
        *pixel,
        json!({
            "id": "pixel-9",
            "name": "Pixel 9",
            "platform": "android",
            "hardware": "1080 × 2424, 420 dpi",
            "runtimes": [
                "system-images/android-36/google_apis/arm64-v8a/",
                "system-images/android-35/google_apis/arm64-v8a/"
            ]
        })
    );
    assert_eq!(json["runtimes"][2]["platform"], "android");
    assert_eq!(json["unavailable"], json!([]));
}

#[tokio::test]
async fn list_simulator_models_says_why_android_cannot_be_made_without_a_system_image() {
    let h = Harness::new(vec![]);
    h.backend.set_android(FakeAndroid::NoSystemImage);
    let text = h.text("list_simulator_models", json!({})).await;
    assert!(
        text.ends_with(&format!("\n\nAndroid: {FAKE_NO_SYSTEM_IMAGE}")),
        "{text}"
    );
    let json: serde_json::Value = serde_json::from_str(
        &h.text("list_simulator_models", json!({"format": "json"}))
            .await,
    )
    .unwrap();
    assert_eq!(
        json["unavailable"],
        json!([{"platform": "android", "reason": FAKE_NO_SYSTEM_IMAGE}])
    );
    assert_eq!(json["models"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn create_simulator_makes_an_android_emulator_from_a_profile() {
    let h = Harness::new(vec![]);
    h.backend.set_android(FakeAndroid::SystemImages);
    let text = h
        .text(
            "create_simulator",
            json!({
                "name": "TetherTest Pixel",
                "model": "pixel-9",
                "os_version": "system-images/android-35/google_apis/arm64-v8a/"
            }),
        )
        .await;
    assert_eq!(
        text,
        "Created the Android emulator \"TetherTest Pixel\" (Pixel 9 on Android 15), id TetherTest_Pixel. It is shut down; boot_device starts it."
    );
    assert_eq!(summaries(&h)[0], "Create Android emulator TetherTest Pixel");
    assert_eq!(
        tether_core::tools::simulators::created_simulator_id(&text),
        Some("TetherTest_Pixel")
    );
    let created = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .find(|d| d.id == "TetherTest_Pixel")
        .unwrap();
    assert_eq!(created.kind, DeviceKind::Emulator);
    assert_eq!(created.state, DeviceState::Shutdown);
    assert!(h.approvals.asked_titles().is_empty());

    // A name whose AVD ID is taken is refused, and the emulator there is left alone.
    let taken = failure(
        h.call(
            "create_simulator",
            json!({"name": "TetherTest/Pixel", "model": "Pixel 9"}),
        )
        .await,
    );
    assert_eq!(
        taken,
        "An Android emulator with the AVD ID TetherTest_Pixel already exists. Choose another name."
    );
    // So is a name with no letter or digit to make an AVD ID from.
    let nameless = failure(
        h.call(
            "create_simulator",
            json!({"name": "Ωμέγα", "model": "Pixel 9"}),
        )
        .await,
    );
    assert!(
        nameless.contains("at least one letter or digit"),
        "{nameless}"
    );
    assert_eq!(h.backend.created().len(), 1);
}

#[test]
fn the_created_simulators_id_is_read_from_the_answer() {
    use tether_core::tools::simulators::created_simulator_id;
    assert_eq!(
        created_simulator_id(
            "Created the simulator \"a, id b\" (iPhone 17 on iOS 26.3), id FAKE-1. It is shut down; boot_device starts it."
        ),
        Some("FAKE-1")
    );
    assert_eq!(created_simulator_id("Nothing was made."), None);
}

#[tokio::test]
async fn create_simulator_without_a_runtime_leaves_the_choice_to_the_host() {
    let h = Harness::new(vec![]);
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Created-B", "model": "iPad (A16)"}),
    )
    .await;
    assert_eq!(h.backend.created()[0].2, None);
}

#[tokio::test]
async fn create_simulator_reports_what_the_host_refused() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call(
            "create_simulator",
            json!({"name": "TetherTest-Created-C", "model": "Nokia 3310"}),
        )
        .await,
    );
    assert_eq!(message, "No device type is called \"Nokia 3310\".");
    assert!(h.backend.created().is_empty());
}

#[tokio::test]
async fn create_simulator_needs_a_name_and_a_model() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(
            h.call("create_simulator", json!({"model": "iPhone 17"}))
                .await
        ),
        "create_simulator: \"name\" is required."
    );
    assert_eq!(
        invalid(
            h.call("create_simulator", json!({"name": "A", "model": "  "}))
                .await
        ),
        "create_simulator: \"model\" is required."
    );
    assert_eq!(
        invalid(
            h.call(
                "create_simulator",
                json!({"name": "A\nB", "model": "iPhone 17"})
            )
            .await
        ),
        "create_simulator: \"name\" must be a name without control characters."
    );
}

#[tokio::test]
async fn delete_simulator_asks_by_name_then_shuts_down_and_deletes() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text("delete_simulator", json!({"device": "Fake iPhone"}))
        .await;
    assert_eq!(
        text,
        "Deleted the simulator \"Fake iPhone\" (FAKE-IPHONE) with every app and all the data on it. It was running, so it was shut down first."
    );
    assert_eq!(h.backend.deleted(), ["FAKE-IPHONE"]);
    assert_eq!(
        h.approvals.asked_titles(),
        ["Delete the simulator Fake iPhone?"]
    );
    {
        let asked = h.approvals.asked.lock().unwrap();
        let detail = asked[0].detail.clone().unwrap();
        assert!(
            detail.contains("Test Agent")
                && detail.contains("Fake iPhone (FAKE-IPHONE)")
                && detail.contains("Every app and all the data on it are erased")
                && detail.contains("shut down first"),
            "{detail}"
        );
        assert_eq!(asked[0].tool, "delete_simulator");
    }
    assert_eq!(summaries(&h), ["Delete simulator Fake iPhone"]);
    let devices = h.host.registry.devices(true).await;
    assert!(devices.iter().all(|d| d.id != "FAKE-IPHONE"));
}

#[tokio::test]
async fn deleting_a_shut_down_simulator_does_not_mention_a_shutdown() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text("delete_simulator", json!({"device": "FAKE-IPAD"}))
        .await;
    assert_eq!(
        text,
        "Deleted the simulator \"Fake iPad\" (FAKE-IPAD) with every app and all the data on it."
    );
}

#[tokio::test]
async fn a_declined_deletion_deletes_nothing() {
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    match h
        .call("delete_simulator", json!({"device": "FAKE-IPAD"}))
        .await
    {
        Err(ToolFailure::Denied(message)) => {
            assert_eq!(
                message,
                "The user declined to delete the simulator Fake iPad."
            )
        }
        other => panic!("{other:?}"),
    }
    assert!(h.backend.deleted().is_empty());
}

#[tokio::test]
async fn an_answer_for_the_session_does_not_cover_the_next_deletion() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowOnce),
    ]);
    h.text("delete_simulator", json!({"device": "FAKE-IPAD"}))
        .await;
    h.text("delete_simulator", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert_eq!(
        h.approvals.asked_titles(),
        [
            "Delete the simulator Fake iPad?",
            "Delete the simulator Fake iPhone?"
        ]
    );
    assert_eq!(h.backend.deleted(), ["FAKE-IPAD", "FAKE-IPHONE"]);
}

#[tokio::test]
async fn a_real_device_is_refused_before_anyone_is_asked() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    let message = failure(
        h.call("delete_simulator", json!({"device": "FAKE-PHONE"}))
            .await,
    );
    assert_eq!(
        message,
        "delete_simulator deletes simulators and Android emulators only, and Fake Phone is a real device. Nothing was deleted."
    );
    assert!(h.approvals.asked_titles().is_empty());
    assert!(h.backend.deleted().is_empty());
}

#[tokio::test]
async fn an_android_emulator_is_deleted_as_in_tethers_menu_after_asking() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    with_android_and_tv(&h);
    let text = h
        .text("delete_simulator", json!({"device": "FAKE-ANDROID"}))
        .await;
    assert!(
        text.starts_with("Deleted the Android emulator \"Fake Pixel\" (FAKE-ANDROID)"),
        "{text}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        ["Delete the Android emulator Fake Pixel?"]
    );
    assert_eq!(h.backend.deleted(), ["FAKE-ANDROID"]);
}

#[tokio::test]
async fn delete_simulator_never_picks_the_only_booted_device() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    assert_eq!(
        invalid(h.call("delete_simulator", json!({})).await),
        "delete_simulator: \"device\" is required."
    );
    assert!(h.approvals.asked_titles().is_empty());
    assert!(h.backend.deleted().is_empty());
}

#[tokio::test]
async fn simulator_management_tools_cannot_run_inside_a_batch() {
    let h = Harness::new(vec![]);
    for tool in [
        "create_simulator",
        "clone_simulator",
        "erase_simulator",
        "delete_simulator",
    ] {
        let message = invalid(
            h.call(
                "batch",
                json!({"steps": [{"tool": tool, "arguments": {"name": "A", "model": "iPhone 17"}}]}),
            )
            .await,
        );
        assert_eq!(
            message,
            format!("batch: step 1: {tool} cannot run inside a batch.")
        );
    }
}

// MARK: Cloning and erasing Apple simulators

#[tokio::test]
async fn cloning_a_simulator_returns_a_new_shut_down_device_and_keeps_the_source() {
    let h = Harness::new(vec![]);
    let source = h.host.registry.resolve(Some("FAKE-IPAD")).await.unwrap();
    let text = h
        .text(
            "clone_simulator",
            json!({"device": "Fake iPad", "name": "  Checkout flow  "}),
        )
        .await;
    let id = tether_core::tools::simulators::created_simulator_id(&text).unwrap();
    assert_ne!(id, source.id);
    let copy = h.host.registry.resolve(Some(id)).await.unwrap();
    assert_eq!(copy.name, "Checkout flow");
    assert_eq!(copy.state, DeviceState::Shutdown);
    assert_eq!(copy.model_name, source.model_name);
    assert_eq!(copy.os_version, source.os_version);
    assert_eq!(
        summaries(&h),
        ["Clone simulator Fake iPad as Checkout flow"]
    );
    assert!(h.approvals.asked_titles().is_empty());
    h.session.close().await;
    assert_eq!(h.host.registry.resolve(Some(id)).await.unwrap(), copy);
    assert_eq!(
        h.host.registry.resolve(Some("FAKE-IPAD")).await.unwrap(),
        source
    );
}

#[tokio::test]
async fn erasing_even_a_temporary_simulator_asks_each_time_and_keeps_its_id() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowAlways),
        Some(ApprovalDecision::Deny),
    ]);
    h.text(
        "create_simulator",
        json!({"name": "Scratch", "model": "iPhone 17", "temporary": true}),
    )
    .await;
    let args = json!({"device": "Scratch"});
    for _ in 0..2 {
        let text = h.text("erase_simulator", args.clone()).await;
        assert!(text.contains("Scratch") && text.contains("FAKE-CREATED-1"));
    }
    let refused = denied(h.call("erase_simulator", args).await);
    assert!(refused.contains("declined to erase the simulator Scratch"));
    assert_eq!(h.backend.wiped(), ["FAKE-CREATED-1", "FAKE-CREATED-1"]);
    let requests = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(requests.len(), 3);
    for request in requests {
        assert_eq!(request.tool, "erase_simulator");
        assert!(request.erases_data && request.asked_every_time && !request.can_stop_asking);
        assert_eq!(request.device_id.as_deref(), Some("FAKE-CREATED-1"));
        let detail = request.detail.unwrap();
        assert!(detail.contains("Scratch (FAKE-CREATED-1)") && detail.contains("cannot be undone"));
    }
    assert!(h.backend.deleted().is_empty());
    assert_eq!(h.session.close().await, ["FAKE-CREATED-1"]);
}

#[tokio::test]
async fn cloning_and_erasing_require_an_explicit_shut_down_apple_simulator_before_asking() {
    let h = Harness::new(vec![]);
    with_android_and_tv(&h);
    h.host.registry.shutdown("FAKE-ANDROID").await.unwrap();
    let original = h.host.registry.devices(false).await;
    for tool in ["clone_simulator", "erase_simulator"] {
        for device in [Value::Null, json!(""), json!("   ")] {
            let message = invalid(
                h.call(tool, json!({"device": device, "name": "Copy"}))
                    .await,
            );
            assert!(message.contains("\"device\" is required"), "{message}");
        }
        for (id, reason) in [
            ("FAKE-ANDROID", "Android emulator"),
            ("FAKE-PHONE", "real device"),
            ("FAKE-IPHONE", "shutdown_device"),
        ] {
            let message = failure(h.call(tool, json!({"device": id, "name": "Copy"})).await);
            assert!(message.contains(reason), "{message}");
        }
    }
    for name in [
        Value::Null,
        json!("   "),
        json!("a\nb"),
        json!("x".repeat(129)),
    ] {
        let message = invalid(
            h.call(
                "clone_simulator",
                json!({"device": "FAKE-IPAD", "name": name}),
            )
            .await,
        );
        assert!(message.contains("\"name\""), "{message}");
    }
    assert!(h.approvals.asked_titles().is_empty());
    assert!(h.backend.wiped().is_empty());
    assert_eq!(h.host.registry.devices(false).await, original);
}

// MARK: The catalog

#[test]
fn erasing_and_deleting_simulators_ask_first() {
    for tool in [
        Tool::Rotate,
        Tool::GoBack,
        Tool::HideKeyboard,
        Tool::CreateSimulator,
        Tool::CloneSimulator,
    ] {
        assert!(!tool.needs_approval(), "{tool:?}");
    }
    assert!(Tool::DeleteSimulator.needs_approval());
    assert!(Tool::EraseSimulator.needs_approval());
    let named = tether_core::tools::catalog::parse_allow("erase_simulator").unwrap();
    assert!(named.tools.is_empty());
    assert_eq!(named.still_ask, [Tool::EraseSimulator]);
}

#[test]
fn the_new_tools_are_annotated_for_what_they_do() {
    let flags = |tool: Tool| {
        let a = tool.annotations();
        (a.read_only, a.destructive, a.idempotent)
    };
    assert_eq!(flags(Tool::Rotate), (false, Some(false), Some(true)));
    assert_eq!(flags(Tool::GoBack), (false, Some(false), Some(false)));
    assert_eq!(flags(Tool::HideKeyboard), (false, Some(false), Some(true)));
    assert_eq!(
        flags(Tool::ToggleKeyboard),
        (false, Some(false), Some(false))
    );
    assert_eq!(
        flags(Tool::CreateSimulator),
        (false, Some(false), Some(false))
    );
    assert_eq!(flags(Tool::CloneSimulator), flags(Tool::CreateSimulator));
    assert_eq!(flags(Tool::EraseSimulator), flags(Tool::DeleteSimulator));
    assert_eq!(
        flags(Tool::DeleteSimulator),
        (false, Some(true), Some(false))
    );
    // The ones that send input to a device take its turn; creating has no device.
    for tool in [
        Tool::Rotate,
        Tool::GoBack,
        Tool::HideKeyboard,
        Tool::ToggleKeyboard,
        Tool::CloneSimulator,
        Tool::EraseSimulator,
        Tool::DeleteSimulator,
    ] {
        assert!(tool.is_serialized(), "{tool:?}");
    }
    assert!(!Tool::CreateSimulator.is_serialized());
}

#[test]
fn the_schemas_say_what_is_required() {
    let create = Tool::CreateSimulator.input_schema();
    assert_eq!(create["required"], json!(["name", "model"]));
    for key in ["name", "model", "os_version"] {
        assert_eq!(create["properties"][key]["type"], "string", "{key}");
    }
    let delete = Tool::DeleteSimulator.input_schema();
    assert_eq!(delete["required"], json!(["device"]));
    assert_eq!(
        Tool::CloneSimulator.input_schema()["required"],
        json!(["device", "name"])
    );
    assert_eq!(
        Tool::EraseSimulator.input_schema()["required"],
        json!(["device"])
    );
    let launch = Tool::LaunchApp.input_schema();
    assert!(launch.get("required").is_none());
    assert_eq!(launch["properties"]["name"]["type"], "string");
    assert_eq!(launch["properties"]["environment"]["type"], "object");
    assert_eq!(
        launch["properties"]["environment"]["additionalProperties"],
        json!({"type": "string"})
    );
    let apps = Tool::ListApps.input_schema();
    assert_eq!(apps["properties"]["running_only"]["type"], "boolean");
    assert_eq!(apps["properties"]["include_system"]["type"], "boolean");
}

#[test]
fn the_instructions_mention_the_new_tools() {
    let text = tether_core::tools::catalog::instructions();
    for needle in [
        "rotate",
        "go_back",
        "hide_keyboard",
        "toggle_keyboard",
        "running_only",
        "create_simulator",
        "clone_simulator",
        "erase_simulator",
        "delete_simulator",
        "deleting a simulator",
    ] {
        assert!(text.contains(needle), "{needle}");
    }
}

#[test]
fn the_descriptions_say_what_a_device_cannot_do() {
    for (tool, needles) in [
        (Tool::Rotate, &["landscape_left", "real device"][..]),
        (Tool::GoBack, &["Back key", "Menu button", "left edge"][..]),
        (Tool::HideKeyboard, &["Android", "Done", "submits"][..]),
        (Tool::ToggleKeyboard, &["simulator", "text field"][..]),
        (
            Tool::LaunchApp,
            &["name", "environment", "simulators only"][..],
        ),
        (Tool::ListApps, &["running_only"][..]),
        (Tool::CreateSimulator, &["boot_device", "os_version"][..]),
        (
            Tool::DeleteSimulator,
            &["approves", "shut down first", "emulator"][..],
        ),
    ] {
        for needle in needles {
            assert!(
                tool.description().contains(needle),
                "{} lacks {needle}",
                tool.name()
            );
        }
    }
}

// MARK: temporary simulators

#[tokio::test]
async fn create_simulator_temporary_says_it_will_be_deleted_without_asking() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "create_simulator",
            json!({"name": "TetherTest-Temp-A", "model": "iPhone 17 Pro", "temporary": true}),
        )
        .await;
    assert!(
        text.ends_with(
            "It is temporary: Tether deletes it, without asking, when this connection closes or Tether quits."
        ),
        "{text}"
    );
    assert_eq!(h.backend.created_temporary(), ["FAKE-CREATED-1"]);
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn create_simulator_is_not_temporary_unless_asked() {
    let h = Harness::new(vec![]);
    let plain = h
        .text(
            "create_simulator",
            json!({"name": "TetherTest-Plain", "model": "iPhone 17"}),
        )
        .await;
    assert!(!plain.contains("temporary"), "{plain}");
    let explicit = h
        .text(
            "create_simulator",
            json!({"name": "TetherTest-Plain-2", "model": "iPhone 17", "temporary": false}),
        )
        .await;
    assert!(!explicit.contains("temporary"), "{explicit}");
    assert!(h.backend.created_temporary().is_empty());
    // Closing deletes nothing that was not made as temporary.
    assert!(h.session.close().await.is_empty());
    assert!(h.backend.deleted().is_empty());
}

#[tokio::test]
async fn create_simulator_temporary_must_be_a_boolean() {
    let h = Harness::new(vec![]);
    let message = invalid(
        h.call(
            "create_simulator",
            json!({"name": "A", "model": "iPhone 17", "temporary": "yes"}),
        )
        .await,
    );
    assert!(message.contains("temporary"), "{message}");
}

#[tokio::test]
async fn closing_the_connection_deletes_only_its_temporary_simulators_by_id() {
    let h = Harness::new(vec![]);
    // Another connection to the same host made a temporary simulator of its own.
    let other = tether_core::tools::ToolSession::new(
        h.host.clone(),
        tether_core::host::AgentClient::new("Other Agent"),
    );
    let theirs: serde_json::Map<String, Value> = json!({
        "name": "TetherTest-Theirs", "model": "iPhone 17", "temporary": true
    })
    .as_object()
    .unwrap()
    .clone();
    other.call("create_simulator", &theirs).await.unwrap();
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Kept", "model": "iPhone 17"}),
    )
    .await;
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Mine", "model": "iPhone 17", "temporary": true}),
    )
    .await;
    assert_eq!(
        h.backend.created_temporary(),
        ["FAKE-CREATED-1", "FAKE-CREATED-3"]
    );

    assert_eq!(h.session.close().await, ["FAKE-CREATED-3"]);

    assert_eq!(h.backend.deleted(), ["FAKE-CREATED-3"]);
    let left: Vec<String> = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .map(|d| d.id)
        .collect();
    assert!(left.contains(&"FAKE-CREATED-1".to_owned()), "{left:?}");
    assert!(left.contains(&"FAKE-CREATED-2".to_owned()), "{left:?}");
    assert!(!left.contains(&"FAKE-CREATED-3".to_owned()), "{left:?}");
    // The person's own simulators were never touched.
    assert!(left.contains(&"FAKE-IPHONE".to_owned()) && left.contains(&"FAKE-IPAD".to_owned()));
    // Closing again finds nothing more to delete.
    assert!(h.session.close().await.is_empty());
    assert_eq!(other.close().await, ["FAKE-CREATED-1"]);
}

#[tokio::test]
async fn a_booted_temporary_simulator_is_shut_down_before_it_is_deleted() {
    let h = Harness::new(vec![]);
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Booted", "model": "iPhone 17", "temporary": true}),
    )
    .await;
    h.text("boot_device", json!({"device": "FAKE-CREATED-1"}))
        .await;
    assert_eq!(h.session.close().await, ["FAKE-CREATED-1"]);
    assert_eq!(h.backend.deleted(), ["FAKE-CREATED-1"]);
}

#[tokio::test]
async fn the_connection_that_made_a_temporary_simulator_deletes_it_without_asking() {
    // Nobody is ready to approve: a question would be denied.
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Early", "model": "iPhone 17", "temporary": true}),
    )
    .await;
    let text = h
        .text("delete_simulator", json!({"device": "FAKE-CREATED-1"}))
        .await;
    assert!(text.starts_with("Deleted the simulator"), "{text}");
    assert!(h.approvals.asked_titles().is_empty());
    assert_eq!(h.backend.deleted(), ["FAKE-CREATED-1"]);
    // It is gone, so closing has nothing left to delete.
    assert!(h.session.close().await.is_empty());
}

#[tokio::test]
async fn another_connection_and_other_simulators_still_ask_before_deleting() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::Deny),
    ]);
    let other = tether_core::tools::ToolSession::new(
        h.host.clone(),
        tether_core::host::AgentClient::new("Other Agent"),
    );
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Mine", "model": "iPhone 17", "temporary": true}),
    )
    .await;
    h.text(
        "create_simulator",
        json!({"name": "TetherTest-Plain", "model": "iPhone 17"}),
    )
    .await;
    // A simulator this connection did not make as temporary asks, even though it made it.
    let declined = denied(
        h.call("delete_simulator", json!({"device": "FAKE-CREATED-2"}))
            .await,
    );
    assert!(declined.starts_with("The user declined"), "{declined}");
    // Another connection asks about this connection's temporary simulator.
    let map: serde_json::Map<String, Value> = json!({"device": "FAKE-CREATED-1"})
        .as_object()
        .unwrap()
        .clone();
    let refused = denied(other.call("delete_simulator", &map).await);
    assert!(refused.starts_with("The user declined"), "{refused}");
    assert_eq!(h.approvals.asked_titles().len(), 2);
    assert!(h.backend.deleted().is_empty());
}

#[allow(dead_code)]
fn unused(_: Value) {}
