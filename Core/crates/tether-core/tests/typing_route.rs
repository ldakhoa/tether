//! The route a `type_text` call may ask for: `auto`, `direct` or `keys`.

mod common;

use common::Harness;
use serde_json::json;
use tether_core::device::TypingRoute;
use tether_core::model::{DeviceKind, DevicePlatform};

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
