mod common;

use common::Harness;
use serde_json::json;
use tether_core::model::{Point, Rect, TouchPhase, UiElement};
use tether_core::tools::{Tool, ToolFailure};

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

#[tokio::test(start_paused = true)]
async fn combined_filters_apply_to_one_node_and_assertions_are_exact() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![
        button("Save", 40.).disabled(),
        button("Save", 100.)
            .identifier("commit")
            .traits(&["selected"]),
        UiElement::new("Switch", Rect::new(0., 200., 50., 30.))
            .value("1")
            .label("Air"),
        button("Far", 900.),
    ]));
    h.text(
        "tap",
        json!({"label":"Save","role":"AXButton","state":"enabled"}),
    )
    .await;
    assert_eq!(h.phone().touches()[0].1, Point::new(100., 120.));
    h.text(
        "wait_for",
        json!({"label":"Save","identifier":"commit","state":"selected","timeout_ms":0}),
    )
    .await;
    for arguments in [
        json!({"label":"Air","predicate":"checked"}),
        json!({"label":"Save","role":"Button","predicate":"disabled"}),
        json!({"label":"Far","predicate":"hidden"}),
        json!({"label":"Far","predicate":"exists"}),
        json!({"label":"Sav","predicate":"absent"}),
    ] {
        h.text("assert_ui", arguments).await;
    }
    for arguments in [
        json!({"label":"Air","predicate":"unchecked"}),
        json!({"label":"Save","state":"disabled","identifier":"commit"}),
        json!({"label":"Far","predicate":"visible"}),
        json!({"label":"Sav"}),
    ] {
        assert!(matches!(
            h.call("assert_ui", arguments).await,
            Err(ToolFailure::Failed(_))
        ));
    }
    assert!(Tool::AssertUi.annotations().read_only);
    assert!(Tool::SetSlider.is_serialized());
}

#[tokio::test(start_paused = true)]
async fn ref_drag_resolves_both_ends_on_the_same_live_screen() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![button("One", 80.), button("Two", 240.)]));
    h.text("describe_ui", json!({"refs":true})).await;
    phone.set_ui_tree(screen(vec![button("One", 90.), button("Two", 250.)]));
    h.text("drag", json!({"from":"@e1","to":"@e2"})).await;
    let path = phone.touches();
    assert_eq!(path[0], (TouchPhase::Began, Point::new(100., 110.)));
    assert_eq!(
        path.last(),
        Some(&(TouchPhase::Ended, Point::new(100., 270.)))
    );
    phone.set_ui_tree(screen(vec![button("One", 90.), button("Other", 250.)]));
    assert!(
        h.call("drag", json!({"from":"@e1","to":"@e2"}))
            .await
            .is_err()
    );
    assert_eq!(phone.touches(), path);
}

#[tokio::test(start_paused = true)]
async fn hit_test_refuses_a_different_control_and_allows_a_child() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let caption = UiElement::new("StaticText", Rect::new(50., 85., 100., 30.)).label("OK");
    let target = button("OK", 80.).children(vec![caption.clone()]);
    phone.set_ui_tree(screen(vec![target.clone()]));
    h.text("describe_ui", json!({"refs":true})).await;
    phone.set_hit_test_result(Some(button("Dismiss", 80.)));
    for (tool, args) in [
        ("tap", json!({"label":"OK"})),
        ("double_tap", json!({"ref":"@e1"})),
        ("long_press", json!({"identifier":"missing","label":"OK"})),
    ] {
        assert!(h.call(tool, args).await.is_err());
    }
    assert!(phone.touches().is_empty());
    phone.set_hit_test_result(None);
    phone.set_ui_tree(screen(vec![
        target.clone(),
        UiElement::new("Alert", Rect::new(5., 200., 300., 300.)),
    ]));
    assert!(h.call("tap", json!({"label":"OK"})).await.is_err());
    assert!(phone.touches().is_empty());
    phone.set_ui_tree(screen(vec![target]));
    phone.set_hit_test_result(Some(caption));
    h.text("tap", json!({"label":"OK"})).await;
    assert_eq!(phone.touches()[0].1, Point::new(100., 100.));
}

#[tokio::test(start_paused = true)]
async fn targeted_scroll_checks_before_dragging_and_respects_container_clipping_and_limits() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let list = |y| {
        screen(vec![
            button("End", 20.),
            UiElement::new("ScrollArea", Rect::new(20., 100., 200., 300.))
                .identifier("inbox")
                .children(vec![button("End", y)]),
        ])
    };
    phone.show_ui_trees_first(vec![list(500.)]);
    phone.set_ui_tree(list(180.));
    let args = json!({"direction":"down","until":{"label":"End","role":"Button"},"inside":"#inbox","max_passes":1});
    assert!(h.text("scroll", args.clone()).await.contains("1 drag."));
    // The button the tree places below the list is brought to its middle, as far as one drag
    // inside the list (clear of the screen's left edge) can go.
    let path = phone.touches();
    assert_eq!(path[0].1, Point::new(122., 376.));
    assert_eq!(path.last().unwrap().1, Point::new(122., 124.));
    assert!(h.text("scroll", args.clone()).await.contains("0 drags"));
    assert_eq!(phone.touches(), path);
    phone.set_ui_tree(list(500.));
    assert!(h.call("scroll", args).await.is_err());
    assert_eq!(
        phone
            .touches()
            .iter()
            .filter(|(phase, _)| *phase == TouchPhase::Began)
            .count(),
        2
    );
}

#[tokio::test(start_paused = true)]
async fn scoped_scroll_hit_tests_the_swipe_start_and_accepts_a_row_in_the_list() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let row = button("Message", 305.);
    phone.set_ui_tree(screen(vec![
        UiElement::new("ScrollArea", Rect::new(20., 100., 200., 300.))
            .identifier("inbox")
            .children(vec![row.clone()]),
    ]));
    let args = json!({"inside":"#inbox","direction":"down"});
    phone.set_hit_test_result(Some(button("Dismiss", 305.)));
    let error = h.call("scroll", args.clone()).await.unwrap_err();
    assert!(matches!(error, ToolFailure::Failed(message) if message.contains("Dismiss")));
    assert!(phone.touches().is_empty());
    phone.set_hit_test_result(Some(row));
    h.text("scroll", args).await;
    assert_eq!(phone.touches()[0].1, Point::new(120., 325.));
}

#[tokio::test(start_paused = true)]
async fn slider_verifies_readback_and_fails_on_unchanged_or_unknown_values() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let volume = |value: &str| {
        screen(vec![
            UiElement::new("Slider", Rect::new(20., 100., 300., 30.))
                .label("Volume")
                .value(value),
        ])
    };
    phone.show_ui_trees_first(vec![volume("0.25")]);
    phone.set_ui_tree(volume("75 %"));
    let args = json!({"label":"Volume","value":75});
    assert!(h.text("set_slider", args.clone()).await.contains("75%"));
    assert_eq!(phone.touches()[0].1, Point::new(102.5, 115.));
    assert_eq!(phone.touches().last().unwrap().1, Point::new(237.5, 115.));
    phone.set_ui_tree(volume("50%"));
    assert!(h.call("set_slider", args.clone()).await.is_err());
    let before = phone.touches();
    phone.set_ui_tree(volume("medium"));
    assert!(h.call("set_slider", args).await.is_err());
    assert_eq!(before, phone.touches());
}

#[tokio::test]
async fn rejects_malformed_actions_before_any_input() {
    let h = Harness::new(vec![]);
    for (tool, args) in [
        (
            "scroll",
            json!({"direction":"down","until":"Done","max_passes":51}),
        ),
        (
            "scroll",
            json!({"direction":"up","inside":{"typo":"Button"}}),
        ),
        ("drag", json!({"from":"A","to":"B","from_x":4})),
        ("set_slider", json!({"label":"Volume","value":101})),
        ("assert_ui", json!({"state":"bad"})),
        ("simulate_media", json!({"stop":true,"front":"/tmp/file"})),
        ("import_contacts", json!({"path":"relative.vcf"})),
        ("clear_app_data", json!({"bundle_id":"../../foo"})),
        ("clear_contacts", json!({"bundle_id":"com.example.app"})),
        ("clear_photos", json!({"album":"One Album"})),
        (
            "simulate_biometric",
            json!({"sensor":"face_id","action":"unknown"}),
        ),
        ("set_time_zone", json!({"zone":"../etc"})),
        ("set_radio", json!({"radio":"wifi","enabled":"bad"})),
    ] {
        assert!(
            matches!(h.call(tool, args).await, Err(ToolFailure::Invalid(_))),
            "{tool}"
        );
    }
    assert!(h.phone().touches().is_empty());
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn destructive_commands_ask_an_agent_on_every_call_and_never_run_after_denial() {
    use tether_core::host::ApprovalDecision;
    use tether_core::testing::FakeEvent;
    for (tool, args) in [
        (
            "clear_app_data",
            json!({"device":"FAKE-IPHONE","bundle_id":"com.example.Notes"}),
        ),
        (
            "clear_notifications",
            json!({"bundle_id":"com.example.app"}),
        ),
        ("clear_photos", json!({})),
        ("clear_contacts", json!({})),
    ] {
        let h = Harness::new(vec![
            Some(ApprovalDecision::AllowAlways),
            Some(ApprovalDecision::Deny),
        ]);
        h.text(tool, args.clone()).await;
        assert!(h.call(tool, args).await.is_err(), "{tool}");
        assert_eq!(h.approvals.asked_titles().len(), 2);
        assert_eq!(
            h.phone()
                .events()
                .iter()
                .filter(|e| if tool == "clear_app_data" {
                    matches!(e, FakeEvent::ClearAppData(_))
                } else {
                    matches!(e, FakeEvent::Utility(_))
                })
                .count(),
            1
        );
    }
}
