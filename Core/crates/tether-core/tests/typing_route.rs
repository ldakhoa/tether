//! The route a `type_text` call may ask for: `auto`, `direct` or `keys`.

mod common;

use common::Harness;
use serde_json::json;
use tether_core::device::TypingRoute;
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::testing::FakeEvent;
use tether_core::tools::{ToolFailure, ToolOutput};

fn expect_keyboard_refusal(result: Result<ToolOutput, ToolFailure>) {
    let error = match result {
        Err(failure) => failure.to_string(),
        Ok(output) => {
            assert!(output.is_error, "{}", output.joined_text());
            output.joined_text()
        }
    };
    assert!(error.contains("outside the US keyboard layout"), "{error}");
}

#[tokio::test]
async fn automatic_replacement_checks_for_a_refusal_before_select_all_or_delete() {
    let host = Harness::new(vec![]);
    let result = host
        .call(
            "type_text",
            json!({"text":"đổi","clear":true,"submit":true}),
        )
        .await;
    expect_keyboard_refusal(result);
    assert_eq!(host.phone().events(), []);
    assert!(host.phone().typing_routes().is_empty());
}

#[tokio::test]
async fn fill_checks_before_clearing_an_existing_value() {
    use tether_core::model::{Rect, UiElement};
    let host = Harness::new(vec![]);
    host.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("TextField", Rect::new(20.0, 100.0, 300.0, 40.0))
                .label("Note")
                .value("1234"),
        ]),
    );
    let result = host
        .call(
            "fill",
            json!({"fields":[{"label":"Note","text":"đổi"}],"submit":true}),
        )
        .await;
    expect_keyboard_refusal(result);
    let events = host.phone().events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, FakeEvent::Touch(..)))
    );
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, FakeEvent::Key(..))),
        "{events:?}"
    );
}

#[tokio::test]
async fn automatic_replacement_check_leaves_other_typing_routes_alone() {
    let host = Harness::new(vec![]);
    host.text("type_text", json!({"text":"ok","clear":true}))
        .await;
    assert_eq!(host.phone().typing_routes(), [TypingRoute::Auto]);
    // With no clear, the backend tries the edit itself and reports its own failure.
    expect_keyboard_refusal(host.call("type_text", json!({"text":"換"})).await);
    assert_eq!(
        host.phone().typing_routes(),
        [TypingRoute::Auto, TypingRoute::Auto]
    );
}

#[test]
fn the_replacement_refusal_is_public_only_as_an_exact_typing_error() {
    use tether_core::flow::paste_warning;
    let message = "The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.";
    assert_eq!(paste_warning("type_text", message), Some(message));
    assert_eq!(
        paste_warning("type_text", &format!("{message} private")),
        None
    );
    assert_eq!(paste_warning("press_key", message), None);
}

#[tokio::test]
async fn a_chosen_route_reaches_the_simulator_and_auto_stays_the_default() {
    let host = Harness::new(vec![]);
    for arguments in [
        json!({"text":"a"}),
        json!({"text":"b","typing":"auto"}),
        json!({"text":"c","typing":"direct"}),
        json!({"text":"d","typing":"keys"}),
    ] {
        host.text("type_text", arguments).await;
    }
    assert_eq!(
        host.phone().typing_routes(),
        [
            TypingRoute::Auto,
            TypingRoute::Auto,
            TypingRoute::Direct,
            TypingRoute::Keys
        ]
    );
}

#[tokio::test]
async fn direct_typing_is_refused_off_a_simulator_and_with_a_keyboard_layout() {
    let host = Harness::new(vec![]);
    let mut devices = tether_core::testing::sample_devices("fake");
    let mut emulator = devices[0].clone();
    emulator.id = "FAKE-PIXEL".into();
    emulator.name = "Fake Pixel".into();
    emulator.platform = DevicePlatform::Android;
    emulator.kind = DeviceKind::Emulator;
    devices.push(emulator);
    host.backend.set_devices(devices);
    let refused = host
        .call(
            "type_text",
            json!({"device":"FAKE-PIXEL","text":"a","typing":"direct"}),
        )
        .await;
    let said = match refused {
        Ok(output) => {
            assert!(output.is_error, "{}", output.joined_text());
            output.joined_text()
        }
        Err(failure) => failure.to_string(),
    };
    assert!(
        said.contains("direct typing outside an iOS or iPadOS simulator"),
        "{said}"
    );

    let layout = host
        .call(
            "type_text",
            json!({"text":"a","typing":"direct","layout":"us"}),
        )
        .await;
    assert!(layout.is_err(), "direct typing takes no keyboard layout");
    assert!(host.phone().typing_routes().is_empty());
}

#[tokio::test]
async fn direct_replacement_is_one_edit_even_for_an_empty_value() {
    for text in ["東京", ""] {
        let host = Harness::new(vec![]);
        let said = host
            .text(
                "type_text",
                json!({"text":text,"typing":"direct","clear":true}),
            )
            .await;
        assert_eq!(said, "Replaced the focused field.");
        assert_eq!(host.phone().typing_routes(), [TypingRoute::DirectReplace]);
        assert_eq!(host.phone().events(), [FakeEvent::ReplaceText(text.len())]);
    }
}

#[tokio::test]
async fn refusing_direct_replacement_sends_no_select_all_delete_or_return() {
    let host = Harness::new(vec![]);
    host.phone()
        .set_typing_failure(Some("Direct typing was refused."));
    let refused = host
        .call(
            "type_text",
            json!({
                "text": "new", "typing": "direct", "clear": true, "submit": true
            }),
        )
        .await;
    let said = match refused {
        Ok(output) => {
            assert!(output.is_error, "{}", output.joined_text());
            output.joined_text()
        }
        Err(failure) => failure.to_string(),
    };
    assert!(said.contains("Direct typing was refused."), "{said}");
    assert!(
        host.phone().events().is_empty(),
        "{:?}",
        host.phone().events()
    );
}

#[tokio::test]
async fn keys_refuse_other_characters_before_clear_empties_the_field() {
    let host = Harness::new(vec![]);
    let refused = host
        .call(
            "type_text",
            json!({"text":"Café","typing":"keys","clear":true}),
        )
        .await;
    let said = match refused {
        Ok(output) => {
            assert!(output.is_error, "{}", output.joined_text());
            output.joined_text()
        }
        Err(failure) => failure.to_string(),
    };
    assert_eq!(
        said,
        "Typing with keys enters US keyboard characters only. Use auto typing for this text."
    );
    // Nothing was pressed to clear the field, and nothing was typed.
    assert!(
        host.phone().events().is_empty(),
        "{:?}",
        host.phone().events()
    );
    assert!(host.phone().typing_routes().is_empty());
}

#[test]
fn only_the_exact_sandbox_keys_warning_is_public_for_typing() {
    use tether_core::flow::paste_warning;
    let warning = "Typing with keys enters US keyboard characters only. The simulator sandbox blocks direct typing. If no apps are enabled for direct typing on this Mac, try auto without clear to paste.";
    assert_eq!(paste_warning("type_text", warning), Some(warning));
    assert_eq!(
        paste_warning("type_text", &format!("{warning} private")),
        None
    );
    assert_eq!(paste_warning("press_key", warning), None);
}

#[tokio::test]
async fn a_layout_enters_its_own_characters_with_keys_and_clear() {
    let host = Harness::new(vec![]);
    host.call(
        "type_text",
        json!({"text":"é","typing":"keys","layout":"French","clear":true}),
    )
    .await
    .unwrap();
    assert!(!host.phone().events().is_empty());
}

#[test]
fn preserve_only_exact_direct_typing_warnings_from_current_and_older_hosts() {
    use tether_core::flow::paste_warning;
    for reason in [
        "Tether could not connect to the app's typing helper. Launch the app through Tether.",
        "Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input.",
    ] {
        let older = format!(
            "{reason} If you used clear with auto or fill, the field may already be empty."
        );
        for warning in [reason, older.as_str()] {
            assert_eq!(paste_warning("type_text", warning), Some(warning));
            assert_eq!(
                paste_warning("type_text", &format!("{warning} private")),
                None
            );
            assert_eq!(paste_warning("press_key", warning), None);
        }
    }
}
