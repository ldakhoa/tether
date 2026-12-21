mod common;

use common::Harness;
use serde_json::json;
use tether_core::model::{Point, Rect, TouchPhase, UiElement};
use tether_core::testing::FakeSession;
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

/// A screen whose list scrolls under a translucent navigation bar that the tree reports only as
/// its back button and title, as Settings does, with a switch row at `y`.
fn under_bar(y: f64) -> UiElement {
    let switch = UiElement::new("CheckBox", Rect::new(36., y, 330., 28.))
        .label("Show Borders")
        .identifier("borders")
        .traits(&["switch"]);
    screen(vec![
        UiElement::new("Button", Rect::new(16., 62., 44., 44.))
            .label("Back")
            .identifier("BackButton"),
        UiElement::new("Heading", Rect::new(126., 72.7, 150., 22.7)).label("Display"),
        UiElement::new("Group", Rect::new(0., 0., 402., 874.)).children(vec![
            UiElement::new("StaticText", Rect::new(340., 25., 29., 14.)).label("Battery"),
            // A row scrolled out above the screen: the content scrolls.
            UiElement::new("CheckBox", Rect::new(36., -37., 330., 28.)).label("Bold"),
            switch,
            UiElement::new("CheckBox", Rect::new(36., 300., 330., 28.))
                .label("Labels")
                .traits(&["switch"]),
        ]),
    ])
}

/// One live hit test finds the switch at `y` through a bar; the other finds nothing there.
fn hits_switch(phone: &FakeSession, y: f64) {
    let switch = UiElement::new("CheckBox", Rect::new(36., y, 330., 28.))
        .label("Show Borders")
        .identifier("borders")
        .traits(&["switch"]);
    phone.set_hit_test_result(Some(switch.clone()));
    phone.set_hit_test(move |at| {
        Ok((at.y > 106. && switch.frame.contains(at)).then(|| switch.clone()))
    });
}

#[tokio::test(start_paused = true)]
async fn a_target_under_a_navigation_bar_the_tree_does_not_name_is_not_touched() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(under_bar(73.));
    // The hit test sees through the bar to the switch below it.
    hits_switch(&phone, 73.);
    let described = h
        .text("describe_ui", json!({"refs":true,"interactive_only":true}))
        .await;
    let reference = described
        .lines()
        .find(|line| line.contains("Show Borders"))
        .and_then(|line| line.split_whitespace().find(|word| word.starts_with("@e")))
        .expect("a ref for the switch")
        .to_owned();
    for (tool, args) in [
        ("tap", json!({"identifier":"borders"})),
        ("tap", json!({"ref": reference})),
        ("long_press", json!({"label":"Show Borders"})),
    ] {
        let error = h.call(tool, args).await.unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Failed(message) if message.contains("under the bar")),
            "{tool}: {error:?}"
        );
    }
    assert!(phone.touches().is_empty());
    // Below the bar the same switch is touched where a selector touches a switch row.
    phone.set_ui_tree(under_bar(257.));
    hits_switch(&phone, 257.);
    h.text("tap", json!({"identifier":"borders"})).await;
    assert_eq!(phone.touches()[0].1, Point::new(321., 271.));
}

/// Taps `label` on `tree` and returns the result's text and where the touch landed.
async fn tap_on(tree: UiElement, label: &str) -> (String, Point) {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(tree);
    let text = h.text("tap", json!({"label": label})).await;
    let touches = phone.touches();
    assert!(!touches.is_empty(), "{label}: no touch was sent: {text}");
    (text, touches[0].1)
}

#[tokio::test(start_paused = true)]
async fn a_row_scrolled_under_a_centred_title_is_not_touched() {
    // The list reports only the rows on screen, none past its frame, but the top one starts
    // under the bar.
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![
        UiElement::new("Heading", Rect::new(168., 73., 67., 23.)).label("Settings"),
        UiElement::new("Group", Rect::new(0., 0., 402., 874.)).children(vec![
            UiElement::new("Button", Rect::new(16., 3., 370., 54.)).label("General"),
            UiElement::new("Button", Rect::new(16., 57., 370., 54.)).label("Accessibility"),
            UiElement::new("Button", Rect::new(16., 111., 370., 54.)).label("Camera"),
        ]),
    ]));
    let error = h
        .call("tap", json!({"label":"Accessibility"}))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ToolFailure::Failed(message) if message.contains("under the bar")),
        "{error:?}"
    );
    assert!(phone.touches().is_empty());
    h.text("tap", json!({"label":"Camera"})).await;
    assert_eq!(phone.touches()[0].1, Point::new(201., 138.));
}

/// A form scrolled under a navigation bar with a leading and a trailing button and a title, as a
/// sheet's editor has. The rows' frames reach under the bar, and a hit test there finds the bar's
/// buttons or nothing.
fn form_under_bar() -> (
    UiElement,
    impl Fn(Point) -> Option<UiElement> + Send + Sync + 'static,
) {
    let rows = vec![
        UiElement::new("Group", Rect::new(41., -120., 320., 160.)).label("Start Time"),
        UiElement::new("Button", Rect::new(16., 0., 370., 54.)).label("Topic"),
        UiElement::new("Button", Rect::new(16., 71., 370., 74.)).label("Reminder"),
        UiElement::new("Button", Rect::new(16., 145., 370., 54.)).label("Sound"),
    ];
    let bar = vec![
        UiElement::new("Button", Rect::new(20., 82., 77., 36.)).label("Close"),
        UiElement::new("Button", Rect::new(320., 82., 62., 36.)).label("Done"),
        UiElement::new("Heading", Rect::new(157., 90., 88., 21.)).label("Edit Item"),
    ];
    let (above, below): (Vec<UiElement>, Vec<UiElement>) = (bar.clone(), rows[1..].to_vec());
    let mut nodes = vec![UiElement::new("Group", Rect::new(0., 62., 402., 812.)).children(rows)];
    nodes.extend(bar);
    let hit = move |at: Point| {
        let answering = if at.y < 118. { &above } else { &below };
        answering.iter().find(|e| e.frame.contains(at)).cloned()
    };
    (screen(nodes), hit)
}

#[tokio::test(start_paused = true)]
async fn a_row_partly_under_a_navigation_bar_is_touched_below_it_and_one_wholly_under_is_refused() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let (tree, hit) = form_under_bar();
    phone.set_ui_tree(tree);
    phone.set_hit_test(move |at| Ok(hit(at)));
    let described = h.text("describe_ui", json!({"refs":true})).await;
    let reference = |label: &str| {
        described
            .lines()
            .find(|line| line.contains(label))
            .and_then(|line| line.split_whitespace().find(|word| word.starts_with("@e")))
            .unwrap_or_else(|| panic!("a ref for {label}: {described}"))
            .to_owned()
    };
    for args in [json!({"ref": reference("Topic")}), json!({"label":"Topic"})] {
        let error = h.call("tap", args.clone()).await.unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Failed(message)
                if message.contains("under the bar") && message.contains("Close") && message.contains("Scroll it into view")),
            "{args}: {error:?}"
        );
    }
    assert!(phone.touches().is_empty());
    // The row's middle is under the bar; the part below the bar takes the touch.
    for args in [
        json!({"ref": reference("Reminder")}),
        json!({"label":"Reminder"}),
    ] {
        phone.clear_events();
        h.text("tap", args).await;
        assert_eq!(phone.touches()[0].1, Point::new(201., 131.5));
    }
}

#[tokio::test(start_paused = true)]
async fn a_navigation_bar_group_clips_rows_listed_directly_beside_it() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let bar = UiElement::new("Group", Rect::new(0., 62., 402., 54.)).identifier("Row controls");
    let title = UiElement::new("Heading", Rect::new(149., 73., 104., 22.)).label("Row controls");
    let overflow = UiElement::new("Button", Rect::new(0., 840., 402., 90.)).label("Later row");
    for y in [30., 52.] {
        let row = UiElement::new("Button", Rect::new(0., y, 402., 90.)).label("Target row");
        phone.set_ui_tree(screen(vec![
            bar.clone(),
            row.clone(),
            overflow.clone(),
            title.clone(),
        ]));
        phone.set_hit_test(move |point| {
            Ok((point.y >= 116. && row.frame.contains(point)).then(|| row.clone()))
        });
        let result = h.call("tap", json!({"label":"Target row"})).await;
        if y == 30. {
            let error = result.unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Failed(message)
                if message.contains("under the bar") && message.contains("Row controls")
                    && message.contains("Scroll it into view")),
                "{error:?}"
            );
            assert!(phone.touches().is_empty());
        } else {
            result.unwrap();
            assert_eq!(phone.touches()[0].1, Point::new(201., 129.));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn targets_beside_elements_that_are_not_a_navigation_bar_stay_tappable() {
    let map = |nodes| UiElement::new("Group", Rect::new(0., 0., 402., 874.)).children(nodes);
    let floating = || UiElement::new("Button", Rect::new(340., 62., 44., 44.)).label("Locate me");
    // A full-screen map with a button floating at its top right: the pin beside it is reached.
    let map = |mut nodes: Vec<UiElement>| {
        nodes.insert(
            0,
            UiElement::new("Image", Rect::new(0., 0., 402., 874.)).label("Map"),
        );
        map(nodes)
    };
    let (text, at) = tap_on(
        screen(vec![
            floating(),
            map(vec![
                UiElement::new("Button", Rect::new(180., 70., 30., 30.)).label("Pin"),
            ]),
        ]),
        "Pin",
    )
    .await;
    assert_eq!(at, Point::new(195., 85.));
    assert!(!text.contains("Note"), "{text}");
    // The same over a canvas with a title-less back button at its leading edge: nothing scrolls,
    // so nothing is under a bar.
    let (text, _) = tap_on(
        screen(vec![
            UiElement::new("Button", Rect::new(16., 62., 44., 44.)).label("Close"),
            map(vec![
                UiElement::new("Button", Rect::new(180., 70., 30., 30.)).label("Pin"),
            ]),
        ]),
        "Pin",
    )
    .await;
    assert!(text.contains("Note:") && text.contains("Close"), "{text}");
    // A chip over a scrolling list: the row beside the chip is touched, with a note.
    let list = |rows| UiElement::new("ScrollArea", Rect::new(0., 0., 402., 874.)).children(rows);
    let (text, at) = tap_on(
        screen(vec![
            UiElement::new("Button", Rect::new(150., 70., 100., 32.)).label("New messages"),
            list(vec![
                UiElement::new("Button", Rect::new(0., 60., 402., 50.)).label("Inbox"),
                UiElement::new("Button", Rect::new(0., 110., 402., 50.)).label("Drafts"),
            ]),
        ]),
        "Inbox",
    )
    .await;
    assert_eq!(at, Point::new(201., 85.));
    assert!(
        text.contains("Note:") && text.contains("New messages"),
        "{text}"
    );
    // A menu button floating over a scrolling list, without a title: the same.
    let (text, at) = tap_on(
        screen(vec![
            UiElement::new("Button", Rect::new(16., 62., 44., 44.)).label("Menu"),
            list(vec![
                UiElement::new("Button", Rect::new(0., 60., 402., 50.)).label("Inbox"),
                UiElement::new("Button", Rect::new(0., 900., 402., 50.)).label("Spam"),
            ]),
        ]),
        "Inbox",
    )
    .await;
    assert_eq!(at, Point::new(201., 85.));
    assert!(text.contains("Note:") && text.contains("Menu"), "{text}");
    // A row below the chip has no note.
    let (text, _) = tap_on(
        screen(vec![
            UiElement::new("Button", Rect::new(150., 70., 100., 32.)).label("New messages"),
            list(vec![
                UiElement::new("Button", Rect::new(0., 110., 402., 50.)).label("Drafts"),
            ]),
        ]),
        "Drafts",
    )
    .await;
    assert!(!text.contains("Note"), "{text}");
    // A close button level with the status bar of a full-screen player.
    let (text, _) = tap_on(
        screen(vec![
            UiElement::new("StaticText", Rect::new(30., 14., 50., 20.)).label("9:41"),
            UiElement::new("GenericElement", Rect::new(330., 18., 40., 14.)).label("Battery"),
            map(vec![
                UiElement::new("Button", Rect::new(180., 10., 40., 30.)).label("Done"),
            ]),
        ]),
        "Done",
    )
    .await;
    assert!(!text.contains("Note"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn large_titles_landscape_split_view_and_android_toolbars_do_not_block_their_content() {
    // A large title above a list that has not scrolled: the first row is below it.
    let (text, _) = tap_on(
        screen(vec![
            UiElement::new("Heading", Rect::new(16., 100., 120., 41.)).label("Settings"),
            UiElement::new("Group", Rect::new(0., 0., 402., 874.)).children(vec![
                UiElement::new("Button", Rect::new(20., 150., 362., 52.)).label("General"),
                UiElement::new("Button", Rect::new(20., 880., 362., 52.)).label("Privacy"),
            ]),
        ]),
        "General",
    )
    .await;
    assert!(!text.contains("Note"), "{text}");
    // Landscape: the bar is shorter and the leading inset wider; a row below it is touched.
    let landscape = |y| {
        UiElement::new("Application", Rect::new(0., 0., 874., 402.)).children(vec![
            UiElement::new("Button", Rect::new(62., 8., 44., 44.)).label("Back"),
            UiElement::new("Heading", Rect::new(362., 18., 150., 22.)).label("Display"),
            UiElement::new("Group", Rect::new(0., 0., 874., 402.)).children(vec![
                UiElement::new("Button", Rect::new(62., -40., 750., 44.)).label("Bold"),
                UiElement::new("Button", Rect::new(62., y, 750., 44.)).label("Row"),
            ]),
        ])
    };
    let (text, _) = tap_on(landscape(80.), "Row").await;
    assert!(!text.contains("Note"), "{text}");
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(landscape(10.));
    assert!(h.call("tap", json!({"label":"Row"})).await.is_err());
    // iPad split view: the detail column's bar does not reach over the sidebar.
    let (text, at) = tap_on(
        UiElement::new("Application", Rect::new(0., 0., 1032., 1376.)).children(vec![
            UiElement::new("Button", Rect::new(340., 30., 44., 44.)).label("Back"),
            UiElement::new("Heading", Rect::new(611., 40., 150., 22.)).label("General"),
            UiElement::new("ScrollArea", Rect::new(0., 0., 320., 1376.)).children(vec![
                UiElement::new("Button", Rect::new(16., 40., 288., 44.)).label("Wi-Fi"),
            ]),
            UiElement::new("ScrollArea", Rect::new(320., 0., 712., 1376.)).children(vec![
                UiElement::new("Button", Rect::new(340., 120., 672., 44.)).label("About"),
            ]),
        ]),
        "Wi-Fi",
    )
    .await;
    assert_eq!(at, Point::new(160., 62.));
    assert!(!text.contains("Note"), "{text}");
    // Android: the app bar is a group above the list, not over it.
    let (text, _) = tap_on(
        screen(vec![
            UiElement::new("Group", Rect::new(0., 0., 402., 874.)).children(vec![
                UiElement::new("Group", Rect::new(0., 0., 402., 120.)).children(vec![
                    UiElement::new("Button", Rect::new(4., 64., 48., 48.)).label("Navigate up"),
                    UiElement::new("StaticText", Rect::new(72., 72., 200., 30.)).label("Inbox"),
                ]),
                UiElement::new("ScrollArea", Rect::new(0., 120., 402., 754.)).children(vec![
                    UiElement::new("Button", Rect::new(0., 120., 402., 72.)).label("Message"),
                ]),
            ]),
        ]),
        "Message",
    )
    .await;
    assert!(!text.contains("Note"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn scrolling_until_an_element_beside_a_chip_finds_it_without_dragging() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![
        UiElement::new("Button", Rect::new(150., 70., 100., 32.)).label("New messages"),
        UiElement::new("ScrollArea", Rect::new(0., 0., 402., 874.)).children(vec![
            UiElement::new("Button", Rect::new(0., 60., 402., 50.)).label("Inbox"),
            UiElement::new("Button", Rect::new(0., 900., 402., 50.)).label("Spam"),
        ]),
    ]));
    let text = h
        .text("scroll", json!({"direction":"down","until":"Inbox"}))
        .await;
    assert!(text.contains("0 drags"), "{text}");
    assert!(phone.touches().is_empty());
}
