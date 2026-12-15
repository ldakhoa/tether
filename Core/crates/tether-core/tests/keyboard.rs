//! Hardware typing and key sequences through the same tool pipeline as an MCP call.

mod common;

use common::Harness;
use serde_json::json;
use tether_core::keyboard::MAX_SEQUENCE;
use tether_core::model::{HidKey, KeyPhase};
use tether_core::testing::FakeEvent;
use tether_core::tools::{Tool, ToolFailure};

fn keys(h: &Harness) -> Vec<(HidKey, KeyPhase)> {
    h.phone()
        .events()
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::Key(key, phase) => Some((key, phase)),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn clear_and_submit_use_the_selected_hardware_layout() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "type_text",
            json!({
                "text": "aé", "layout": "French", "clear": true, "submit": true,
            }),
        )
        .await;
    assert!(text.ends_with("Pressed Return."), "{text}");
    let downs: Vec<_> = keys(&h)
        .into_iter()
        .filter_map(|(key, phase)| (phase == KeyPhase::Down).then_some(key))
        .collect();
    assert_eq!(
        downs,
        [
            HidKey::LEFT_COMMAND,
            HidKey(0x14),
            HidKey::DELETE_BACKWARD,
            HidKey(0x14),
            HidKey(0x1f),
            HidKey::RETURN,
        ]
    );
    assert_eq!(
        h.feed.finished()[0].summary,
        "Clear and type 2 characters and submit"
    );
}

#[tokio::test]
async fn invalid_text_never_clears_or_types_a_prefix() {
    let h = Harness::new(vec![]);
    for layout in ["fr", "unknown"] {
        let error = h
            .call(
                "type_text",
                json!({
                    "layout": layout, "text": "secret😺", "clear": true, "submit": true,
                }),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, ToolFailure::Invalid(_)));
        assert!(!error.to_string().contains("secret"));
    }
    assert!(keys(&h).is_empty());
}

#[tokio::test]
async fn each_chord_releases_its_modifiers_before_the_next_key() {
    use KeyPhase::*;
    let h = Harness::new(vec![]);
    let answer = h
        .text(
            "press_key",
            json!({"sequence": ["cmd+shift+a", "tab", "p"]}),
        )
        .await;
    assert_eq!(answer, "Pressed 3 keys.");
    assert_eq!(
        keys(&h),
        [
            (HidKey::LEFT_SHIFT, Down),
            (HidKey::LEFT_COMMAND, Down),
            (HidKey(4), Down),
            (HidKey(4), Up),
            (HidKey::LEFT_COMMAND, Up),
            (HidKey::LEFT_SHIFT, Up),
            (HidKey::TAB, Down),
            (HidKey::TAB, Up),
            (HidKey(0x13), Down),
            (HidKey(0x13), Up),
        ]
    );
    assert_eq!(h.feed.finished()[0].summary, "Press a sequence of 3 keys");
}

#[tokio::test]
async fn invalid_sequences_send_nothing() {
    let h = Harness::new(vec![]);
    for args in [
        json!({"sequence": []}),
        json!({"sequence": vec!["a"; MAX_SEQUENCE + 1]}),
        json!({"sequence": ["tab", "no-such-key"]}),
        json!({"sequence": ["tab", "ctrl++a"]}),
        json!({"sequence": ["tab", "hyper+x"]}),
        json!({"sequence": ["tab", 1]}),
        json!({"sequence": ["tab"], "key": "return"}),
        json!({"sequence": ["tab"], "modifiers": ["shift"]}),
    ] {
        assert!(
            matches!(
                h.call("press_key", args.clone()).await,
                Err(ToolFailure::Invalid(_))
            ),
            "{args}"
        );
    }
    assert!(keys(&h).is_empty());
    let error = h
        .call("press_key", json!({"sequence": ["a", "secret"]}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("position 2"));
    assert!(!error.to_string().contains("secret"));
}

#[test]
fn keyboard_schemas_describe_the_optional_forms() {
    let keys = Tool::PressKey.input_schema();
    assert!(!keys.contains_key("required"));
    assert_eq!(keys["properties"]["sequence"]["maxItems"], MAX_SEQUENCE);
    assert_eq!(keys["properties"]["sequence"]["items"]["type"], "string");
    let text = Tool::TypeText.input_schema();
    assert_eq!(text["required"], json!(["text"]));
    for name in ["us", "fr", "de", "gb"] {
        assert!(
            text["properties"]["layout"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
    }
}
