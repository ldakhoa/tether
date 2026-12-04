//! `accessibility_audit` against the scripted host: what it finds on a screen with planted
//! problems, narrowing to part of the screen, and the largest-text check putting the text size
//! back.

mod common;

use common::*;
use serde_json::json;
use tether_core::model::*;
use tether_core::settings::*;
use tether_core::testing::FakeEvent;
use tether_core::tools::{Tool, ToolFailure};

fn screen(children: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
        .label("Fixture")
        .children(children)
}

/// The fixture's problems: an unlabeled icon button, a 30×30 button, two different buttons
/// both called "Edit".
fn planted() -> UiElement {
    screen(vec![
        UiElement::new("Button", Rect::new(346.0, 62.0, 44.0, 44.0)).identifier("close"),
        UiElement::new("Button", Rect::new(16.0, 200.0, 30.0, 30.0)).label("Add"),
        UiElement::new("Button", Rect::new(16.0, 300.0, 120.0, 44.0)).label("Edit"),
        UiElement::new("Button", Rect::new(16.0, 400.0, 120.0, 44.0)).label("Edit"),
        UiElement::new("StaticText", Rect::new(16.0, 500.0, 200.0, 22.0)).label("All good"),
    ])
}

#[test]
fn the_tool_is_read_only_and_asks_nobody() {
    let tool = Tool::AccessibilityAudit;
    assert_eq!(tool.name(), "accessibility_audit");
    assert_eq!(Tool::from_name("accessibility_audit"), Some(tool));
    assert!(tool.annotations().read_only);
    assert!(!tool.needs_approval());
    assert!(!tool.is_serialized());
    let schema = tool.input_schema();
    for key in [
        "device",
        "label",
        "identifier",
        "area",
        "contrast",
        "largest_text",
    ] {
        assert!(schema["properties"][key].is_object(), "{key}");
    }
    assert!(tool.description().contains("WCAG"));
}

#[tokio::test]
async fn finds_the_planted_problems() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(planted());
    let text = h.text("accessibility_audit", json!({})).await;
    assert!(
        text.starts_with(
            "Accessibility audit: 1 error, 2 warnings, no notices among 5 elements on screen."
        ),
        "{text}"
    );
    for line in [
        "- [label-1] Control without a label: Button #close (346,62 44×44)",
        "- [touch-target-1] Touch target is 30×30 pt, smaller than 44×44 pt: Button \"Add\" (16,200 30×30)",
        "- [duplicate-label-1] 2 controls are all called \"Edit\": Button \"Edit\" (16,300 120×44); Button \"Edit\" (16,400 120×44)",
        "  Fix: ",
        "  Why: ",
    ] {
        assert!(text.contains(line), "missing {line:?} in\n{text}");
    }
    // Reading changes nothing on the device.
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Setting(_)))
    );
}

#[tokio::test]
async fn narrows_to_an_element_or_an_area() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(planted());
    let text = h
        .text("accessibility_audit", json!({"identifier": "close"}))
        .await;
    assert!(
        text.contains("[label-1]") && !text.contains("touch-target"),
        "{text}"
    );
    let text = h
        .text(
            "accessibility_audit",
            json!({"area": {"x": 0, "y": 180, "width": 402, "height": 80}}),
        )
        .await;
    assert!(
        text.contains("[touch-target-1]") && !text.contains("[label-1]"),
        "{text}"
    );

    let failure = h
        .call("accessibility_audit", json!({"label": "Nowhere"}))
        .await
        .unwrap_err();
    assert!(
        failure
            .to_string()
            .starts_with("No element with label \"Nowhere\""),
        "{failure}"
    );
    let invalid = h
        .call(
            "accessibility_audit",
            json!({"label": "Edit", "identifier": "close"}),
        )
        .await;
    assert!(
        matches!(invalid, Err(ToolFailure::Invalid(_))),
        "{invalid:?}"
    );
    let invalid = h
        .call(
            "accessibility_audit",
            json!({"area": {"x": 0, "y": 0, "width": 0, "height": 10}}),
        )
        .await;
    assert!(
        matches!(invalid, Err(ToolFailure::Invalid(_))),
        "{invalid:?}"
    );
}

#[tokio::test]
async fn the_largest_text_check_switches_the_size_and_back() {
    let h = Harness::new(vec![]);
    let normal = screen(vec![
        UiElement::new("StaticText", Rect::new(16.0, 100.0, 300.0, 34.0)).label("Title"),
        UiElement::new("Button", Rect::new(16.0, 200.0, 200.0, 44.0)).label("Continue"),
    ]);
    let large = screen(vec![
        UiElement::new("StaticText", Rect::new(16.0, 100.0, 370.0, 140.0)).label("Title"),
        UiElement::new("Button", Rect::new(300.0, 260.0, 200.0, 80.0)).label("Continue"),
    ]);
    let phone = h.phone();
    phone.set_ui_tree(normal.clone());
    phone.show_ui_trees_first(vec![normal, large.clone(), large]);
    let text = h
        .text(
            "accessibility_audit",
            json!({"largest_text": true, "contrast": false}),
        )
        .await;
    assert!(
        text.contains("- [large-text-1] Control is pushed off the screen at the largest text size: Button \"Continue\" (300,260 200×80)"),
        "{text}"
    );
    let sizes: Vec<ContentSize> = phone
        .events()
        .into_iter()
        .filter_map(|e| match e {
            FakeEvent::Setting(DeviceSetting::ContentSize(size)) => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(
        sizes,
        [
            ContentSize::AccessibilityExtraExtraExtraLarge,
            ContentSize::Large
        ]
    );
}
