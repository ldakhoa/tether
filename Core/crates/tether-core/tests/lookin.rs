//! The `lookin_*` tools against a scripted LookinServer host.

mod common;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use common::*;
use serde_json::json;
use tether_core::device::with_cancellation;
use tether_core::host::{ActivityOutcome, ApprovalDecision};
use tether_core::lookin::fake::FakeLookinHost;
use tether_core::lookin::*;
use tether_core::model::Rect;
use tether_core::tools::{Content, Tool, ToolFailure};
use tokio_util::sync::CancellationToken;

const DEVICE: &str = "FAKE-IPHONE";

fn app(bundle_id: &str, port: u16) -> LookinApp {
    LookinApp {
        device_id: DEVICE.into(),
        physical: false,
        port,
        process_id: Some(100),
        bundle_id: Some(bundle_id.into()),
        name: Some("Notes Demo".into()),
        server_version: Some("1.2.8".into()),
        protocol_version: 7,
        supported: true,
        in_background: false,
        screen_width: Some(402.0),
        screen_height: Some(874.0),
    }
}

fn node(parent: Option<u32>, view: u64, chain: &[&str], frame: Rect) -> LookinNode {
    LookinNode {
        parent,
        view_oid: Some(view),
        layer_oid: view + 1,
        class_name: chain[0].into(),
        class_chain: chain.iter().map(|c| c.to_string()).collect(),
        frame,
        bounds: Rect::new(0.0, 0.0, frame.width, frame.height),
        hidden: false,
        alpha: 1.0,
        is_key_window: false,
        view_controller: None,
        ivar_names: vec![],
        special_trace: None,
        custom_title: None,
        background_alpha: None,
        can_capture_image: true,
    }
}

/// window #1 › root #10 (NotesViewController) › title label #20, password field #30,
/// hidden button #40, empty view #50; root's bounds scrolled by 50.
fn screen() -> Vec<LookinNode> {
    let mut window = node(
        None,
        1,
        &["UIWindow", "UIView"],
        Rect::new(0.0, 0.0, 402.0, 874.0),
    );
    window.is_key_window = true;
    let mut root = node(Some(0), 10, &["UIView"], Rect::new(0.0, 0.0, 402.0, 874.0));
    root.view_controller = Some("NotesViewController".into());
    root.bounds = Rect::new(0.0, 50.0, 402.0, 874.0);
    let mut label = node(
        Some(1),
        20,
        &["UILabel", "UIView"],
        Rect::new(16.0, 150.0, 200.0, 21.0),
    );
    label.ivar_names = vec!["NotesViewController._titleLabel".into()];
    let field = node(
        Some(1),
        30,
        &["UITextField", "UIControl", "UIView"],
        Rect::new(16.0, 200.0, 300.0, 34.0),
    );
    let mut button = node(
        Some(1),
        40,
        &["UIButton", "UIControl", "UIView"],
        Rect::new(16.0, 260.0, 100.0, 44.0),
    );
    button.hidden = true;
    let empty = node(Some(1), 50, &["UIView"], Rect::new(16.0, 320.0, 0.0, 0.0));
    vec![window, root, label, field, button, empty]
}

fn attributes() -> Vec<LookinAttribute> {
    let attribute =
        |group: &str, identifier: &str, attr_type: i64, value: LookinValue| LookinAttribute {
            group: group.into(),
            section: identifier[..identifier.rfind('_').unwrap()].into(),
            identifier: identifier.into(),
            title: None,
            attr_type,
            value,
        };
    vec![
        attribute(
            "l",
            "l_f_f",
            20,
            LookinValue::Rect(Rect::new(16.0, 150.0, 200.0, 21.0)),
        ),
        attribute("vl", "vl_v_h", 14, LookinValue::Bool(false)),
        attribute("vl", "vl_v_o", 12, LookinValue::Number(1.0)),
        attribute(
            "vl",
            "vl_b_b",
            27,
            LookinValue::Color {
                red: 1.0,
                green: 1.0,
                blue: 1.0,
                alpha: 1.0,
            },
        ),
        attribute("lb", "lb_t_t", 24, LookinValue::Text("Notes".into())),
    ]
}

struct Setup {
    h: Harness,
    lookin: Arc<FakeLookinHost>,
}

fn setup(script: Vec<Option<ApprovalDecision>>) -> Setup {
    let lookin = Arc::new(FakeLookinHost::default());
    lookin.add_app(app("com.example.Notes", 47164), screen());
    lookin.set_attributes(21, attributes());
    lookin.set_attributes(20, attributes());
    lookin.set_property(20, LookinProperty::Text, "Notes");
    lookin.set_property(20, LookinProperty::AccessibilityIdentifier, "title");
    lookin.set_property(30, LookinProperty::IsSecureTextEntry, "YES");
    lookin.set_property(30, LookinProperty::Text, "hunter2");
    lookin.set_property(30, LookinProperty::Placeholder, "Password");
    lookin.set_property(40, LookinProperty::CurrentTitle, "Delete");
    let host = lookin.clone();
    let h = Harness::with(script, move |tool_host| tool_host.lookin = Some(host));
    Setup { h, lookin }
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[tokio::test]
async fn status_lists_the_apps_that_expose_lookinserver() {
    let s = setup(vec![]);
    s.h.text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    let text = s.h.text("lookin_status", json!({})).await;
    assert_eq!(
        text,
        "1 app on Fake iPhone exposes LookinServer:\n- Notes Demo (com.example.Notes): LookinServer 1.2.8, foreground, screen 402×874"
    );

    let empty = Harness::with(vec![], |host| {
        host.lookin = Some(Arc::new(FakeLookinHost::default()))
    });
    let text = empty.text("lookin_status", json!({})).await;
    assert!(
        text.starts_with("No app on Fake iPhone is exposing LookinServer."),
        "{text}"
    );
}

#[tokio::test]
async fn the_hierarchy_shows_ids_text_and_screen_frames() {
    let s = setup(vec![]);
    let text = s.h.text("lookin_hierarchy", json!({})).await;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "Notes Demo (com.example.Notes) on Fake iPhone: 5 views (1 hidden not shown; include_hidden shows them). Ids (#) are for the other lookin_ tools; frames are (x,y width×height) in screen points."
    );
    assert_eq!(lines[1], "#1 UIWindow (0,0 402×874) key-window");
    assert_eq!(
        lines[2],
        "  #10 UIView (0,0 402×874) vc=NotesViewController"
    );
    // The root's bounds are scrolled by 50, which moves its subviews up.
    assert_eq!(
        lines[3],
        "    #20 UILabel \"Notes\" id=\"title\" (16,100 200×21) ivar=NotesViewController._titleLabel"
    );
    // A secure field's text is never read.
    assert_eq!(
        lines[4],
        "    #30 UITextField secure placeholder=\"Password\" (16,150 300×34)"
    );
    assert_eq!(lines[5], "    #50 UIView (16,270 0×0) zero-size");
    assert!(
        !s.lookin
            .reads()
            .iter()
            .any(|r| r.oid == 30 && r.property == LookinProperty::Text)
    );

    let hidden =
        s.h.text(
            "lookin_hierarchy",
            json!({"include_hidden": true, "include_text": false}),
        )
        .await;
    assert!(
        hidden.contains("#40 UIButton (16,210 100×44) hidden"),
        "{hidden}"
    );

    let subtree =
        s.h.text("lookin_hierarchy", json!({"root": "#10", "max_depth": 0}))
            .await;
    assert_eq!(subtree.lines().count(), 2, "{subtree}");
    assert!(subtree.lines().nth(1).unwrap().starts_with("#10 UIView"));

    let limited = s.h.text("lookin_hierarchy", json!({"limit": 2})).await;
    assert!(limited.ends_with("… 3 more. Narrow it with root, max_depth or lookin_find_views."));
}

#[tokio::test]
async fn attributes_name_what_can_change() {
    let s = setup(vec![]);
    let text =
        s.h.text("lookin_view_attributes", json!({"id": "#20"}))
            .await;
    assert_eq!(
        text,
        "#20 UILabel \"Notes\" id=\"title\" (16,100 200×21) ivar=NotesViewController._titleLabel, layer #21\n\
         [Layout]\n  frame: {x 16, y 150, width 200, height 21}\n\
         [View and layer]\n  hidden: false\n  alpha: 1\n  background_color: #FFFFFF\n\
         [Label]\n  text: \"Notes\"\n\
         lookin_modify_view can change: hidden, alpha, frame, background_color, text."
    );
    let missing = failure(s.h.call("lookin_view_attributes", json!({"id": 999})).await);
    assert!(
        missing.starts_with("There is no view #999 in Notes Demo"),
        "{missing}"
    );
}

#[tokio::test]
async fn images_of_one_view_or_the_screen() {
    let s = setup(vec![]);
    let output =
        s.h.call(
            "lookin_view_image",
            json!({"id": "#20", "include_subviews": false}),
        )
        .await
        .unwrap();
    assert!(matches!(
        &output.content[0],
        Content::Image {
            mime_type: "image/png",
            ..
        }
    ));
    assert_eq!(
        output.joined_text(),
        "#20 UILabel (16,100 200×21) alone, without subviews, 1×1 pixels."
    );
    let screen = s.h.call("lookin_view_image", json!({})).await.unwrap();
    assert!(screen.joined_text().starts_with("The screen of Notes Demo"));
    assert_eq!(s.lookin.images(), [(Some(21), false), (None, true)]);
}

#[tokio::test]
async fn status_as_json() {
    let s = setup(vec![]);
    s.h.text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    let value: serde_json::Value =
        serde_json::from_str(&s.h.text("lookin_status", json!({"format": "json"})).await).unwrap();
    assert_eq!(value["device"], "Fake iPhone");
    assert_eq!(value["foreground"], "com.example.Notes");
    assert_eq!(
        value["apps"][0],
        json!({
            "name": "Notes Demo", "bundleId": "com.example.Notes", "displayName": "Notes Demo (com.example.Notes)",
            "serverVersion": "1.2.8", "protocolVersion": 7, "supported": true, "inBackground": false,
            "foreground": true, "screen": {"width": 402.0, "height": 874.0},
        })
    );
    assert!(value["setup"].as_str().unwrap().contains("LookinServer"));

    let empty = Harness::with(vec![], |host| {
        host.lookin = Some(Arc::new(FakeLookinHost::default()))
    });
    let value: serde_json::Value =
        serde_json::from_str(&empty.text("lookin_status", json!({"format": "json"})).await)
            .unwrap();
    assert_eq!(value["apps"], json!([]));
    assert_eq!(value["foreground"], serde_json::Value::Null);
}

#[tokio::test]
async fn the_hierarchy_as_json() {
    let s = setup(vec![]);
    let value: serde_json::Value = serde_json::from_str(
        &s.h.text(
            "lookin_hierarchy",
            json!({"format": "json", "include_hidden": true}),
        )
        .await,
    )
    .unwrap();
    assert_eq!(
        value["app"],
        json!({"name": "Notes Demo", "bundleId": "com.example.Notes"})
    );
    assert_eq!(value["screen"], json!({"width": 402.0, "height": 874.0}));
    assert_eq!(value["total"], 6);
    assert_eq!(value["omitted"], 0);
    let views = value["views"].as_array().unwrap();
    let ids: Vec<u64> = views.iter().map(|v| v["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [1, 10, 20, 30, 40, 50]);
    assert_eq!(views[0]["parent"], serde_json::Value::Null);
    assert_eq!(views[0]["keyWindow"], true);
    assert_eq!(views[0]["classChain"], json!(["UIWindow", "UIView"]));
    assert_eq!(views[1]["viewController"], "NotesViewController");
    let label = &views[2];
    assert_eq!(label["parent"], 10);
    assert_eq!(label["layer"], 21);
    assert_eq!(label["depth"], 2);
    assert_eq!(label["text"], "Notes");
    assert_eq!(label["identifier"], "title");
    assert_eq!(label["ivars"], json!(["NotesViewController._titleLabel"]));
    assert_eq!(
        label["frame"],
        json!({"x": 16.0, "y": 150.0, "width": 200.0, "height": 21.0})
    );
    // The root's bounds are scrolled by 50, which moves its subviews up on screen.
    assert_eq!(
        label["screen"],
        json!({"x": 16.0, "y": 100.0, "width": 200.0, "height": 21.0})
    );
    assert_eq!(label["canDraw"], true);
    // A secure field says so and carries no text.
    assert_eq!(views[3]["secure"], true);
    assert_eq!(views[3]["placeholder"], "Password");
    assert!(views[3].get("text").is_none());
    assert_eq!(views[4]["hidden"], true);
    assert_eq!(views[4]["effectivelyHidden"], true);

    let visible: serde_json::Value = serde_json::from_str(
        &s.h.text("lookin_hierarchy", json!({"format": "json", "limit": 2}))
            .await,
    )
    .unwrap();
    assert_eq!(visible["views"].as_array().unwrap().len(), 2);
    assert_eq!(visible["total"], 5);
    assert_eq!(visible["omitted"], 3);
    assert_eq!(visible["hiddenLeftOut"], 1);
}

#[tokio::test]
async fn attributes_as_json_in_groups() {
    let s = setup(vec![]);
    let value: serde_json::Value = serde_json::from_str(
        &s.h.text(
            "lookin_view_attributes",
            json!({"id": "#20", "format": "json"}),
        )
        .await,
    )
    .unwrap();
    assert_eq!(value["view"]["id"], 20);
    assert_eq!(value["view"]["parent"], 10);
    let groups = value["groups"].as_array().unwrap();
    let titles: Vec<&str> = groups.iter().map(|g| g["id"].as_str().unwrap()).collect();
    assert_eq!(titles, ["l", "vl", "lb"]);
    assert_eq!(groups[0]["title"], "Layout");
    assert_eq!(
        groups[0]["attributes"][0],
        json!({
            "id": "l_f_f", "name": "frame", "type": 20,
            "value": {"type": "rect", "x": 16.0, "y": 150.0, "width": 200.0, "height": 21.0},
            "display": "{x 16, y 150, width 200, height 21}",
        })
    );
    assert_eq!(groups[1]["attributes"][2]["value"]["hex"], "#FFFFFF");
    assert_eq!(
        groups[2]["attributes"][0]["value"],
        json!({"type": "text", "value": "Notes"})
    );
    assert_eq!(
        value["settable"],
        json!(["hidden", "alpha", "frame", "background_color", "text"])
    );
}

/// The text of a `UITextField`.
fn field_text_attribute(text: &str) -> LookinAttribute {
    LookinAttribute {
        group: "tf".into(),
        section: "tf_t".into(),
        identifier: "tf_t_t".into(),
        title: None,
        attr_type: 24,
        value: LookinValue::Text(text.into()),
    }
}

#[tokio::test]
async fn a_secure_fields_text_attribute_is_never_shown() {
    let s = setup(vec![]);
    s.lookin
        .set_attributes(31, vec![field_text_attribute("hunter2")]);
    let text =
        s.h.text("lookin_view_attributes", json!({"id": "#30"}))
            .await;
    assert!(!text.contains("hunter2"), "{text}");
    assert!(text.contains("(secure)"), "{text}");
    let value =
        s.h.text(
            "lookin_view_attributes",
            json!({"id": "#30", "format": "json"}),
        )
        .await;
    assert!(!value.contains("hunter2"), "{value}");
    let value: serde_json::Value = serde_json::from_str(&value).unwrap();
    assert_eq!(
        value["groups"][0]["attributes"][0]["value"],
        json!({"type": "secure"})
    );
}

#[tokio::test]
async fn changing_a_secure_fields_text_does_not_show_the_old_text() {
    let s = setup(vec![Some(ApprovalDecision::AllowForSession)]);
    let change = json!({"id": "#30", "attribute": "text", "value": "opensesame"});
    s.lookin
        .set_attributes(31, vec![field_text_attribute("hunter2")]);
    let text = s.h.text("lookin_modify_view", change.clone()).await;
    assert!(!text.contains("hunter2"), "{text}");
    assert!(
        text.starts_with("Set text of #30 UITextField from (secure) to \"opensesame\"."),
        "{text}"
    );

    // A field that shows what is typed into it still reports its old text.
    s.lookin
        .set_property(30, LookinProperty::IsSecureTextEntry, "NO");
    s.lookin
        .set_attributes(31, vec![field_text_attribute("Groceries")]);
    let text = s.h.text("lookin_modify_view", change).await;
    assert!(
        text.starts_with("Set text of #30 UITextField from \"Groceries\""),
        "{text}"
    );
}

#[tokio::test]
async fn several_images_in_one_call() {
    let s = setup(vec![]);
    let output =
        s.h.call(
            "lookin_view_image",
            json!({"ids": ["#20", 10, "#999"], "include_subviews": false, "format": "json"}),
        )
        .await
        .unwrap();
    let Content::Text(text) = &output.content[0] else {
        panic!("the text comes first: {:?}", output.content);
    };
    let value: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(
        value["images"],
        json!([
            {"id": 20, "image": 0, "width": 1, "height": 1},
            {"id": 10, "image": 1, "width": 1, "height": 1},
        ])
    );
    assert_eq!(value["failed"][0]["id"], 999);
    assert_eq!(value["remaining"], json!([]));
    let images = output
        .content
        .iter()
        .filter(|c| matches!(c, Content::Image { .. }))
        .count();
    assert_eq!(images, 2);
    assert_eq!(s.lookin.images(), [(Some(21), false), (Some(11), false)]);
    assert_eq!(output.summary.as_deref(), Some("Render 3 views"));

    // Past 3 MB, the rest wait for another call; the first is drawn however large.
    s.lookin.set_image_size(2 * 1024 * 1024);
    let output =
        s.h.call(
            "lookin_view_image",
            json!({"ids": ["#20", "#10", "#30"], "format": "json"}),
        )
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(&output.joined_text()).unwrap();
    assert_eq!(value["images"].as_array().unwrap().len(), 1);
    assert_eq!(value["remaining"], json!([10, 30]));
    assert_eq!(output.content.len(), 2);

    let both =
        s.h.call("lookin_view_image", json!({"id": "#20", "ids": ["#10"]}))
            .await;
    assert!(matches!(both, Err(ToolFailure::Invalid(_))), "{both:?}");
    let too_many: Vec<u64> = (0..33).collect();
    let many =
        s.h.call("lookin_view_image", json!({"ids": too_many}))
            .await;
    assert!(matches!(many, Err(ToolFailure::Invalid(_))), "{many:?}");
}

#[tokio::test]
async fn find_views_by_class_text_accessibility_and_state() {
    let s = setup(vec![]);
    let find = |args| {
        let h = &s.h;
        async move { h.text("lookin_find_views", args).await }
    };
    let controls = find(json!({"class": "uicontrol", "hidden": false})).await;
    assert_eq!(
        controls,
        "1 view in Notes Demo (com.example.Notes):\n#30 UITextField secure placeholder=\"Password\" (16,150 300×34) in #10 UIView"
    );
    assert!(find(json!({"text": "notes"})).await.contains("#20 UILabel"));
    assert!(
        find(json!({"accessibility": "TITLE"}))
            .await
            .contains("#20 UILabel")
    );
    assert!(
        find(json!({"text": "Delete"}))
            .await
            .contains("#40 UIButton")
    );
    assert!(
        find(json!({"zero_size": true}))
            .await
            .contains("#50 UIView")
    );
    assert!(find(json!({"hidden": true})).await.contains("#40 UIButton"));
    let in_controller = find(json!({"view_controller": "notes", "class": "UILabel"})).await;
    assert!(in_controller.starts_with("1 view"), "{in_controller}");
    assert_eq!(
        find(json!({"class": "UISwitch"})).await,
        "No view in Notes Demo (com.example.Notes) matches. lookin_hierarchy shows them all."
    );
}

#[tokio::test]
async fn modifying_asks_first_and_targets_the_view_or_layer() {
    let s = setup(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowForSession),
    ]);
    let denied =
        s.h.call(
            "lookin_modify_view",
            json!({"id": "#20", "attribute": "hidden", "value": true}),
        )
        .await;
    assert!(matches!(denied, Err(ToolFailure::Denied(_))), "{denied:?}");
    assert!(s.lookin.changes().is_empty());

    let text =
        s.h.text(
            "lookin_modify_view",
            json!({"id": "#20", "attribute": "hidden", "value": true}),
        )
        .await;
    assert_eq!(
        text,
        "Set hidden of #20 UILabel from false to true. The change lasts until the app updates the view or restarts."
    );
    // `hidden` is a layer attribute, so the layer is the target; its type comes from the server.
    assert_eq!(
        s.lookin.changes()[0],
        LookinChange {
            target_oid: 21,
            setter: "setHidden:".into(),
            attr_type: 14,
            value: LookinValue::Bool(true),
        }
    );

    s.h.text(
        "lookin_modify_view",
        json!({"id": 20, "attribute": "text", "value": "Groceries"}),
    )
    .await;
    // Allowed for the session: no further question.
    s.h.text(
        "lookin_modify_view",
        json!({"id": 20, "attribute": "background_color", "value": "#00FF00"}),
    )
    .await;
    let changes = s.lookin.changes();
    assert_eq!(changes[1].target_oid, 20);
    assert_eq!(changes[1].setter, "setText:");
    assert_eq!(changes[2].setter, "setLks_backgroundColor:");
    assert_eq!(
        s.h.approvals.asked_titles(),
        [
            "Change hidden of view #20 on Fake iPhone?",
            "Change hidden of view #20 on Fake iPhone?",
            "Change text of view #20 on Fake iPhone?",
        ]
    );
    assert_eq!(s.h.feed.finished()[0].outcome, ActivityOutcome::Denied);
}

#[tokio::test]
async fn modifying_checks_the_attribute_exists() {
    let s = setup(vec![Some(ApprovalDecision::AllowForSession)]);
    let message = failure(
        s.h.call(
            "lookin_modify_view",
            json!({"id": 20, "attribute": "corner_radius", "value": 8}),
        )
        .await,
    );
    assert_eq!(
        message,
        "#20 UILabel has no corner_radius attribute. It has: hidden, alpha, frame, background_color, text."
    );
    let invalid =
        s.h.call(
            "lookin_modify_view",
            json!({"id": 20, "attribute": "alpha", "value": "lots"}),
        )
        .await;
    assert_eq!(
        invalid,
        Err(ToolFailure::Invalid(
            "lookin_modify_view: the value for alpha must be a number.".into()
        ))
    );
}

#[tokio::test]
async fn several_apps_resolve_to_the_foreground_one() {
    let s = setup(vec![]);
    let mut other = app("com.example.Other", 47165);
    other.name = Some("Other".into());
    s.lookin.add_app(other, vec![]);
    let message = failure(s.h.call("lookin_hierarchy", json!({})).await);
    assert_eq!(
        message,
        "Several apps on Fake iPhone expose LookinServer: Notes Demo (com.example.Notes), Other (com.example.Other). Pass bundle_id to choose one."
    );
    s.h.text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert!(
        s.h.text("lookin_hierarchy", json!({}))
            .await
            .starts_with("Notes Demo")
    );
    let other =
        s.h.text(
            "lookin_hierarchy",
            json!({"bundle_id": "com.example.other"}),
        )
        .await;
    assert!(
        other.starts_with("Other (com.example.Other) on Fake iPhone: 0 views"),
        "{other}"
    );
    let missing = failure(
        s.h.call("lookin_hierarchy", json!({"bundle_id": "com.nope"}))
            .await,
    );
    assert!(
        missing.ends_with(
            "These apps are: Notes Demo (com.example.Notes), Other (com.example.Other)."
        )
    );
}

#[tokio::test]
async fn background_and_unsupported_apps_explain_themselves() {
    let lookin = Arc::new(FakeLookinHost::default());
    let mut background = app("com.example.Notes", 47164);
    background.in_background = true;
    lookin.add_app(background, screen());
    let host = lookin.clone();
    let h = Harness::with(vec![], move |t| t.lookin = Some(host));
    let message = failure(h.call("lookin_hierarchy", json!({})).await);
    assert!(message.contains("is in the background"), "{message}");
    assert!(
        h.text("lookin_status", json!({}))
            .await
            .contains("in the background: bring it to the front to inspect it")
    );

    let lookin = Arc::new(FakeLookinHost::default());
    let mut newer = app("com.example.Notes", 47164);
    newer.supported = false;
    newer.protocol_version = 8;
    newer.server_version = Some("1.3.0".into());
    lookin.add_app(newer, vec![]);
    let h = Harness::with(vec![], move |t| t.lookin = Some(lookin));
    let message = failure(h.call("lookin_hierarchy", json!({})).await);
    assert_eq!(
        message,
        "Notes Demo (com.example.Notes) runs LookinServer 1.3.0 (protocol 8), which Tether cannot talk to. Use LookinServer 1.2.x in the app."
    );
}

#[tokio::test]
async fn host_errors_reach_the_agent() {
    let s = setup(vec![]);
    s.lookin.fail(Some(LookinError::Timeout(
        "LookinServer did not answer the hierarchy request in time.".into(),
    )));
    assert_eq!(
        failure(s.h.call("lookin_hierarchy", json!({})).await),
        "LookinServer did not answer the hierarchy request in time."
    );
    let plain = Harness::new(vec![]);
    // Without a Lookin host the tools are not listed, and calling one says why.
    assert!(!plain.host.offers(Tool::LookinStatus) && plain.host.offers(Tool::Tap));
    assert!(s.h.host.offers(Tool::LookinModifyView));
    assert_eq!(
        failure(plain.call("lookin_status", json!({})).await),
        "View inspection through LookinServer is not available in this build of Tether."
    );
}

/// Answers nothing, ever.
struct Silent;

#[async_trait]
impl LookinHost for Silent {
    async fn apps(&self, _: &str, _: bool) -> LookinResult<Vec<LookinApp>> {
        std::future::pending().await
    }
    async fn hierarchy(&self, _: &LookinApp) -> LookinResult<Vec<LookinNode>> {
        std::future::pending().await
    }
    async fn attributes(&self, _: &LookinApp, _: u64) -> LookinResult<Vec<LookinAttribute>> {
        std::future::pending().await
    }
    async fn image(&self, _: &LookinApp, _: Option<u64>, _: bool) -> LookinResult<LookinImage> {
        std::future::pending().await
    }
    async fn read(
        &self,
        _: &LookinApp,
        _: Vec<LookinPropertyRequest>,
    ) -> LookinResult<Vec<Option<String>>> {
        std::future::pending().await
    }
    async fn modify(&self, _: &LookinApp, _: LookinChange) -> LookinResult<Vec<LookinAttribute>> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn calls_stop_when_cancelled() {
    let h = Harness::with(vec![], |t| t.lookin = Some(Arc::new(Silent)));
    let token = CancellationToken::new();
    let cancel = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    });
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        with_cancellation(token, h.call("lookin_hierarchy", json!({}))),
    )
    .await
    .expect("the call returns once cancelled");
    assert_eq!(result, Err(ToolFailure::Cancelled));
}

#[tokio::test(start_paused = true)]
async fn a_hold_replaced_during_attribute_lookup_cannot_modify_the_view() {
    use tether_core::device_holds::{DeviceHolds, fake::FakeDeviceHolds};
    struct Lookup(Arc<FakeLookinHost>, Arc<FakeDeviceHolds>, bool);
    #[async_trait]
    impl LookinHost for Lookup {
        async fn apps(&self, id: &str, physical: bool) -> LookinResult<Vec<LookinApp>> {
            self.0.apps(id, physical).await
        }
        async fn hierarchy(&self, app: &LookinApp) -> LookinResult<Vec<LookinNode>> {
            self.0.hierarchy(app).await
        }
        async fn attributes(
            &self,
            app: &LookinApp,
            oid: u64,
        ) -> LookinResult<Vec<LookinAttribute>> {
            let result = self.0.attributes(app, oid).await;
            if self.2 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                assert!(self.1.release(DEVICE).await);
                self.1.agent_call(DEVICE).await.unwrap();
            }
            result
        }
        async fn image(&self, _: &LookinApp, _: Option<u64>, _: bool) -> LookinResult<LookinImage> {
            unreachable!()
        }
        async fn read(
            &self,
            _: &LookinApp,
            _: Vec<LookinPropertyRequest>,
        ) -> LookinResult<Vec<Option<String>>> {
            unreachable!()
        }
        async fn modify(
            &self,
            app: &LookinApp,
            change: LookinChange,
        ) -> LookinResult<Vec<LookinAttribute>> {
            self.0.modify(app, change).await
        }
    }
    for replaced in [false, true] {
        let holds = Arc::new(FakeDeviceHolds::default());
        let lookin = setup(vec![]).lookin;
        let h = Harness::with(vec![Some(ApprovalDecision::AllowOnce)], |host| {
            host.holds = Some(holds.clone());
            host.lookin = Some(Arc::new(Lookup(lookin.clone(), holds.clone(), replaced)));
        });
        h.session.keep_to_device_holds();
        let out = h
            .call(
                "lookin_modify_view",
                json!({"device":DEVICE,"id":"#20","attribute":"hidden","value":true}),
            )
            .await;
        assert_eq!(lookin.changes().len(), usize::from(!replaced), "{out:?}");
        if replaced {
            assert!(out.unwrap_err().to_string().contains("ended"));
        } else {
            assert!(!out.unwrap().is_error);
        }
    }
}
