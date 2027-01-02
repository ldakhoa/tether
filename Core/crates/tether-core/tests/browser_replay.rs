mod common;

use common::Harness;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tether_core::flow::browser::replay;
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::model::{Rect, UiElement};
use tether_core::tools::{ToolFailure, ToolOutput};
use tokio_util::sync::CancellationToken;

const DEVICE: &str = "FAKE-IPHONE";

fn button() -> UiElement {
    UiElement::new("Button", Rect::new(10.0, 100.0, 100.0, 50.0))
        .label("Private label")
        .identifier("go")
}

fn setup() -> Harness {
    let harness = Harness::new(vec![]);
    harness.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![button()]),
    );
    harness.phone().set_hit_test(|_| Ok(Some(button())));
    harness
}

async fn send(
    harness: &Harness,
    device: &str,
    arguments: Value,
) -> Result<ToolOutput, ToolFailure> {
    replay(
        harness.host.clone(),
        AgentClient::new("Browser"),
        device.into(),
        arguments.to_string(),
        CancellationToken::new(),
        || true,
    )
    .await
}

async fn report(harness: &Harness, arguments: Value) -> Value {
    let result = send(harness, DEVICE, arguments).await.unwrap();
    serde_json::from_str(&result.joined_text()).unwrap()
}

#[tokio::test]
async fn a_comparison_pins_checks_and_real_actions_to_one_registration() {
    let harness = setup();
    let registration = harness.phone().review_registration();
    let request =
        |mode: &str| json!({"mode":mode, "step":{"tap":{"id":"go"}}, "registration":registration});
    assert_eq!(report(&harness, request("check")).await["status"], "ready");
    harness.phone().set_emulator_generation("replacement");
    for mode in ["check", "verify"] {
        assert!(send(&harness, DEVICE, request(mode)).await.is_err());
    }
    assert!(harness.phone().touches().is_empty());
    let mut fresh = request("verify");
    fresh["registration"] = json!(harness.phone().review_registration());
    assert_eq!(report(&harness, fresh).await["status"], "passed");
    assert_eq!(harness.phone().touches().len(), 2);
}

#[tokio::test]
async fn preflight_accepts_capture_actions_without_reading_or_acting() {
    let harness = setup();
    for step in [
        json!("back"),
        json!("settle"),
        json!({"turnOn":{"id":"quiet"}}),
        json!({"turn_off":{"role":"switch", "index":0, "within":10}}),
        json!("ime_action"),
        json!({"type":{"secret":"INPUT_1"}}),
        json!({"type":{"secret":"INPUT_1","clear":true}}),
        json!({"launch":"com.example.Notes"}),
        json!({"launch":format!("a.{}", "b".repeat(253))}),
        json!({"clear_state":"com.example.Notes"}),
        json!({"button":"home"}),
        json!({"rotate":"portrait"}),
        json!({"fold":"half_open"}),
        json!({"visible":{"id":"go"}}),
        json!({"visible":{"role":"switch","index":0,"checked":false}}),
        json!({"absent":{"label":"Old", "exact":true}}),
        json!({"tap":[0,1],"viewport":[402,874]}),
        json!({"long_press":{"target":{"id":"go"},"duration_ms":500},"expect":{"gone":[{"id":"go"}]}}),
        json!({"pinch":{"target":[0.4,0.5],"scale":1.5},"viewport":[402,874]}),
        json!({"swipe":{"from":[0,0],"to":[1,1],"duration_ms":30000},"viewport":[402,874]}),
        json!({"scroll":{"direction":"up","until":{"id":"go","within":10}}}),
    ] {
        let result = send(&harness, DEVICE, json!({"mode":"check","step":step})).await;
        assert_eq!(
            result
                .unwrap_or_else(|error| panic!("{step}: {error}"))
                .joined_text(),
            r#"{"status":"ready"}"#
        );
    }
    assert!(harness.feed.finished().is_empty());
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn gesture_preflight_requires_integer_milliseconds_and_a_numeric_zoom() {
    let harness = setup();
    for step in [
        json!({"longPressOn":{"on":"go","durationMs":30000}}),
        json!({"pinch":{"target":"go","duration_ms":30000,"scale":1.25}}),
        json!({"swipe":{"from":[0,0],"to":[1,1],"duration_ms":875},"viewport":[402,874]}),
    ] {
        let ready = report(&harness, json!({"mode":"check","step":step})).await;
        assert_eq!(ready["status"], "ready", "{step}");
    }
    for step in [
        json!({"long_press":{"target":"go","duration_ms":"30001"}}),
        json!({"longPressOn":{"on":"go","durationMs":30001.0}}),
        json!({"long_press":{"target":"go","duration_ms":875.0}}),
        json!({"pinch":{"target":"go","scale":1.5,"duration_ms":30001.0}}),
        json!({"pinch":{"target":"go","scale":1.5,"duration_ms":null}}),
        json!({"pinch":{"target":"go","scale":"1.5"}}),
        json!({"pinch":{"target":"go","scale":"1"}}),
        json!({"pinch":{"target":"go","scale":1.0}}),
        json!({"swipe":{"from":[0,0],"to":[1,1],"duration_ms":"875"},"viewport":[402,874]}),
    ] {
        let result = send(&harness, DEVICE, json!({"mode":"check","step":step})).await;
        assert!(matches!(result, Err(ToolFailure::Invalid(_))), "{step}");
    }
    assert!(harness.feed.finished().is_empty());
    assert!(harness.approvals.asked_titles().is_empty());
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn malformed_and_non_capture_steps_never_reach_a_tool_or_approval() {
    let harness = setup();
    for step in [
        json!({"type":"literal"}),
        json!({"type":{"secret":"INPUT","text":"literal"}}),
        json!({"type":{"secret":"INPUT","submit":true}}),
        json!({"type":{"secret":"INPUT","clear":"true"}}),
        json!({"type":{"secret":"INPUT","clear":true,"submit":true}}),
        json!({"ime_action":{"key":"a"}}),
        json!({"key":"ime_action"}),
        json!({"open_url":"https://example.org"}),
        json!({"terminate":"app"}),
        json!({"network":"offline"}),
        json!({"network":"online"}),
        json!({"key":"enter"}),
        json!({"launch":{"bundle_id":"app","environment":{"TEST":"ok"}}}),
        json!({"launch":"/tmp/app"}),
        json!({"button":{"button":"lock","hold_ms":500}}),
        json!({"fold":{"angle":120}}),
        json!({"wait_for":"ready"}),
        json!({"erase_device":{}}),
        json!({"clear_state":"../bad"}),
        json!({"launch":format!("a.{}", "b".repeat(254))}),
        json!({"clear_state":{"bundle_id":"com.example.Notes"}}),
        json!({"clear_state":"com.example.Notes","device":"other"}),
        json!({"batch":[]}),
        json!({"scroll":"down"}),
        json!({"scroll":{"direction":"left","until":{"id":"go","within":10}}}),
        json!({"scroll":{"direction":"down","until":{"id":"go"}}}),
        json!({"scroll":{"direction":"down","until":{"id":"go","within":null}}}),
        json!({"scroll":{"direction":"down","until":{"id":"go","within":11}}}),
        json!({"scroll":{"direction":"down","until":{"label":"go","within":10}}}),
        json!({"scroll":{"direction":"down","until":{"id":"go","index":0,"within":10}}}),
        json!({"scroll":{"direction":"down","until":{"id":"go","within":10},"distance":0.8}}),
        json!({"scroll":{"direction":"down","until":{"id":"go","within":10}},"viewport":[402,874]}),
        json!({"tap":[0.4,0.5]}),
        json!({"tap":{"id":"${TARGET}"}}),
        json!({"tap":{"device":"other"}}),
        json!({"swipe":{"from":[0,0],"to":[1,1]}}),
        json!({"tap":"go","visible":"ok"}),
        json!({"visible":{"id":"go","checked":"false"}}),
        json!({"turn_on":{"id":"quiet","within":11}}),
        json!({"turnOff":[0.5,0.5]}),
        json!({"turnOn":{"id":"quiet","checked":false}}),
        json!({"long_press":{"target":"go","duration_ms":30001}}),
        json!({"settle":{"timeout_ms":500}}),
    ] {
        assert!(
            matches!(
                send(&harness, DEVICE, json!({"mode":"check","step":step})).await,
                Err(ToolFailure::Invalid(_))
            ),
            "{step}"
        );
    }
    for arguments in [
        json!({"mode":"verify","step":"back","device":"other"}),
        json!({"mode":"run","step":"back"}),
        json!({"mode":"verify","step":{"type":{"secret":"INPUT"}}}),
        json!({"mode":"check","step":{"type":{"secret":"INPUT"}},"input":"sensitive"}),
        json!({"mode":"match","step":"back","input":"sensitive"}),
        json!({"mode":"verify","step":{"type":{"secret":"INPUT"}},"input":"a".repeat(65536)}),
    ] {
        let error = send(&harness, DEVICE, arguments).await.unwrap_err();
        assert!(
            matches!(error, ToolFailure::Invalid(_)) && !error.to_string().contains("sensitive")
        );
    }
    assert!(harness.feed.finished().is_empty());
    assert!(harness.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn only_an_exact_booted_virtual_device_is_eligible() {
    let harness = setup();
    for device in [
        "",
        "FAKE-IPAD",
        "FAKE-PHONE",
        "fake-iphone",
        "FAKE-IPHONE ",
        "Fake iPhone",
        "unknown",
    ] {
        assert!(matches!(
            send(
                &harness,
                device,
                json!({"mode":"verify","step":{"tap":"go"}})
            )
            .await,
            Err(ToolFailure::Denied(_))
        ));
    }
    assert!(harness.feed.finished().is_empty());
    assert!(harness.phone().touches().is_empty());
}

#[tokio::test]
async fn match_and_verify_use_reach_receipts_and_do_not_return_ui_content() {
    let harness = setup();
    for mode in ["match", "verify"] {
        let result = report(&harness, json!({"mode":mode,"step":{"tap":{"id":"go"}}})).await;
        assert_eq!(result["status"], "passed", "{result}");
        assert_eq!(result["evidence"]["reach"], "verified");
        assert!(!result.to_string().contains("Private label"));
    }
    assert_eq!(harness.phone().touches().len(), 4);
}

#[tokio::test]
async fn browser_switch_intent_is_idempotent_and_preserves_the_following_assertion() {
    let control = |on| {
        UiElement::new("Switch", Rect::new(10., 100., 100., 50.))
            .label("Private label")
            .identifier("sound")
            .value(if on { "1" } else { "0" })
    };
    let tree = |on| {
        UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![control(on)])
    };
    for wanted in [false, true] {
        for start in [false, true] {
            let harness = setup();
            let phone = harness.phone();
            phone.set_ui_tree(tree(start));
            phone.set_hit_test(move |_| Ok(Some(control(start))));
            phone.set_tree_after_tap(tree(wanted));
            let action = if wanted { "turnOn" } else { "turn_off" };
            let command = json!({"mode":"verify","step":{(action):{"id":"sound"}}});
            for repeat in [false, true] {
                let result = report(&harness, command.clone()).await;
                assert_eq!(result["status"], "passed", "{result}");
                let evidence = if repeat || start == wanted {
                    json!({"state_change":"already_satisfied"})
                } else {
                    json!({"state_change":"changed","reach":"verified","effect":"confirmed"})
                };
                assert_eq!(result["evidence"], evidence);
                assert!(!result.to_string().contains("Private label"));
                assert_eq!(phone.touches().len(), if start == wanted { 0 } else { 2 });
            }
            let check = report(
                &harness,
                json!({"mode":"verify","step":{"visible":{"id":"sound","checked":wanted}}}),
            )
            .await;
            assert_eq!(check["status"], "passed");
            assert_eq!(phone.touches().len(), if start == wanted { 0 } else { 2 });
        }
    }
}

#[tokio::test]
async fn a_browser_reads_the_checked_state_without_touching_the_control() {
    let harness = setup();
    let switch = |value: &str| {
        UiElement::new("Switch", Rect::new(10., 100., 100., 50.))
            .identifier("sound")
            .label("Private label")
            .value(value)
    };
    for (value, checked) in [("0", false), ("1", true)] {
        harness.phone().set_ui_tree(
            UiElement::new("Application", Rect::new(0., 0., 402., 874.))
                .children(vec![switch(value)]),
        );
        let result = report(
            &harness,
            json!({"mode":"verify","step":{"visible":{"id":"sound","checked":checked}}}),
        )
        .await;
        assert_eq!(result["status"], "passed", "{result}");
        assert!(!result.to_string().contains("Private label"));
    }
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn captured_scroll_checks_the_current_screen_and_stops_as_soon_as_the_id_appears() {
    for mode in ["match", "verify"] {
        let harness = setup();
        let args = json!({"mode":mode,"step":{"scroll":{"direction":"down","until":{"id":"go","within":10}}}});
        let visible = report(&harness, args.clone()).await;
        assert_eq!(visible["status"], "passed", "{visible}");
        assert!(harness.phone().touches().is_empty());
        assert!(visible["evidence"].get("reach").is_none());
        harness.phone().show_ui_trees_first(vec![
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
                .children(vec![button().identifier("different")]),
        ]);
        let scrolled = report(&harness, args).await;
        assert_eq!(scrolled["status"], "passed", "{scrolled}");
        assert_eq!(scrolled["evidence"]["reach"], "delivered");
        assert!(!scrolled.to_string().contains("Private label"));
        assert!(!harness.phone().touches().is_empty());
    }
}

#[tokio::test]
async fn repeated_targets_and_excessive_waits_never_dispatch_a_touch() {
    let harness = setup();
    harness.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .children(vec![button(), button()]),
    );
    let result = report(&harness, json!({"mode":"match","step":{"tap":{"id":"go"}}})).await;
    assert_eq!(result["kind"], "product");
    for step in [
        json!({"tap":{"id":"go","within":11}}),
        json!({"visible":{"id":"go","within":600}}),
        json!({"tap":"go","expect":{"visible":{"id":"done","within":11}}}),
    ] {
        assert!(matches!(
            send(&harness, DEVICE, json!({"mode":"check","step":step})).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert!(harness.phone().touches().is_empty());
}

#[tokio::test]
async fn multiple_effects_are_verified_on_the_new_screen() {
    let harness = setup();
    let done = UiElement::new("StaticText", Rect::new(25.0, 120.0, 100.0, 60.0)).label("Done");
    harness.phone().set_tree_after_tap(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![done]),
    );
    let result = report(&harness,json!({"mode":"verify","step":{"tap":{"id":"go"},"expect":{"appear":[{"text":"Done"}],"gone":[{"id":"go"}]}}})).await;
    assert_eq!(result["status"], "passed", "{result}");
    assert_eq!(result["evidence"]["effect"], "confirmed");
    assert!(result.get("unmet_indices").is_none());
    assert_eq!(harness.phone().touches().len(), 2);
}

#[tokio::test]
async fn verify_reports_only_unmet_positions_in_appear_then_gone_order() {
    let harness = setup();
    let step = json!({"tap":{"id":"go"},"expect":{
        "gone":[{"id":"missing"},{"text":"Private label"}],
        "appear":[{"id":"go"},{"text":"Private page 123"},{"id":"private-id"}]
    }});
    let result = report(&harness, json!({"mode":"verify","step":step})).await;
    assert_eq!(result["evidence"]["effect"], "failed", "{result}");
    assert_eq!(result["unmet_indices"], json!([1, 2, 4]));
    assert_eq!(
        result["message"],
        "unmet expectations: appear #2, appear #3, gone #2"
    );
    assert!(!result.to_string().to_lowercase().contains("private"));
    assert_eq!(harness.phone().touches().len(), 2);
}

#[tokio::test]
async fn flexible_labels_verify_only_after_a_change_and_never_disclose_the_label() {
    let harness = setup();
    let step = json!({"tap":{"id":"go"},"expect":{
        "appear":[{"text":"Page 1/2","ignore_numbers":true,"role":"text"}],
        "gone":[{"text":"Page 1/2"}]
    }});
    let tree = |label: &str| {
        let page = UiElement::new("StaticText", Rect::new(25.0, 180.0, 100.0, 60.0)).label(label);
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .children(vec![button(), page])
    };
    harness.phone().set_ui_tree(tree("Page 3/10"));
    let result = report(&harness, json!({"mode":"verify","step":step})).await;
    assert_eq!(result["kind"], "product", "{result}");
    assert!(harness.phone().touches().is_empty());
    harness.phone().set_ui_tree(tree("Page 1/2"));
    harness.phone().set_tree_after_tap(tree("Page １２/٣"));
    let result = report(&harness, json!({"mode":"verify","step":step})).await;
    assert_eq!(result["evidence"]["effect"], "confirmed", "{result}");
    assert!(!result.to_string().contains("Page"));
    assert_eq!(harness.phone().touches().len(), 2);
}

#[tokio::test]
async fn wrong_viewport_missing_target_and_preexisting_effect_do_not_touch() {
    let harness = setup();
    for (step, kind) in [
        (json!({"tap":[0.2,0.2],"viewport":[200,100]}), "environment"),
        (json!({"tap":{"id":"missing","within":0.001}}), "product"),
        (
            json!({"tap":{"id":"go"},"expect":{"appear":[{"id":"go"}]}}),
            "product",
        ),
    ] {
        let result = report(&harness, json!({"mode":"verify","step":step})).await;
        assert_eq!(result["status"], "failed");
        assert_eq!(result["kind"], kind);
        assert!(result.get("unmet_indices").is_none());
        assert!(result.get("suggestions").is_none());
    }
    assert!(harness.phone().touches().is_empty());
}

#[tokio::test]
async fn a_failed_effect_never_repeats_a_delivered_tap() {
    let harness = setup();
    let result = report(&harness,json!({"mode":"verify","step":{"tap":{"id":"go"},"expect":{"absent":{"id":"go","within":0.001}}}})).await;
    assert_eq!(result["status"], "failed");
    assert_eq!(result["evidence"]["effect"], "failed");
    assert_eq!(result["evidence"]["reach"], "verified");
    assert_eq!(harness.phone().touches().len(), 2);
}

#[tokio::test]
async fn rotation_reaches_the_browser_as_a_confirmation_and_a_missing_keyboard_never_submits() {
    let harness = setup();
    let rotation = report(
        &harness,
        json!({"mode":"match","step":{"rotate":"landscape_left"}}),
    )
    .await;
    assert_eq!(rotation["status"], "passed");
    let action = report(&harness, json!({"mode":"verify","step":"ime_action"})).await;
    assert_eq!(action["status"], "failed");
    assert_eq!(action["kind"], "environment");
    assert!(harness.phone().touches().is_empty());
}

#[tokio::test]
async fn private_typing_reports_only_known_field_warnings() {
    let harness = setup();
    for (warning, reason) in [
        (
            "The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.",
            "typing-replacement-refused",
        ),
        (
            "The focused field did not change after Paste. Check the field before trying again.",
            "paste-unchanged",
        ),
        (
            "The focused field did not change after typing. Check the field before trying again.",
            "typing-unchanged",
        ),
        (
            "No field in the page took the typed text. Tap the field before typing into it.",
            "typing-unfocused",
        ),
        (
            "Focus a field in an app enabled for direct typing on this Mac.",
            "typing-focus",
        ),
        (
            "Direct typing requires a native text field or text view.",
            "typing-unsupported",
        ),
        (
            "Launch the app through Tether and focus an editable field for direct typing.",
            "typing-unavailable",
        ),
        (
            "Tether could not connect to the app's typing helper. Launch the app through Tether. If you used clear with auto or fill, the field may already be empty.",
            "typing-helper-unavailable",
        ),
        (
            "Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input. If you used clear with auto or fill, the field may already be empty.",
            "typing-sandbox",
        ),
        (
            "Direct typing was not confirmed. Check the field before trying again.",
            "typing-unknown",
        ),
    ] {
        for mode in ["match", "verify"] {
            for message in [warning.to_owned(), format!("{warning} fake-input")] {
                harness.phone().set_typing_failure(Some(&message));
                let arguments = json!({
                    "mode":mode, "step":{"type":{"secret":"INPUT_1"}}, "input":"fake-input🐈"
                });
                let result = report(&harness, arguments).await;
                assert_eq!(result["status"], "failed");
                assert_eq!(result["kind"], "environment");
                assert_eq!(result["reason"] == reason, message == warning);
                assert_eq!(result["reason"].is_null(), message != warning);
                assert_eq!(result["message"] == warning, message == warning);
                assert!(!result.to_string().contains("fake-input"));
            }
        }
    }
}

#[tokio::test]
async fn private_text_stays_out_of_reports_and_activity_even_on_failure() {
    let harness = setup();
    for input in ["fake-input-A", "fake-input-B🐈"] {
        let result = report(
            &harness,
            json!({"mode":"verify","step":{"type":{"secret":"INPUT_1","clear":true}},"input":input}),
        )
        .await;
        assert_eq!(
            result["status"],
            if input.is_ascii() { "passed" } else { "failed" }
        );
        assert!(!result.to_string().contains("fake-input"));
        assert!(!format!("{:?}", harness.feed.finished()).contains("fake-input"));
    }
}

#[tokio::test]
async fn losing_access_during_hit_testing_blocks_dispatch() {
    let harness = setup();
    let allowed = Arc::new(AtomicBool::new(true));
    let access = allowed.clone();
    harness.phone().set_hit_test(move |_| {
        access.store(false, Ordering::Release);
        Ok(Some(button()))
    });
    let result = replay(
        harness.host.clone(),
        AgentClient::new("Browser"),
        DEVICE.into(),
        json!({"mode":"match","step":{"tap":"go"}}).to_string(),
        CancellationToken::new(),
        move || allowed.load(Ordering::Acquire),
    )
    .await;
    assert!(matches!(result, Err(ToolFailure::Cancelled)));
    assert!(harness.phone().touches().is_empty());
}

#[tokio::test]
async fn cancellation_during_the_device_queue_cannot_leave_a_late_action() {
    let harness = setup();
    let lock = harness.host.locks.lock(DEVICE).await;
    let token = CancellationToken::new();
    let running = tokio::spawn(replay(
        harness.host.clone(),
        AgentClient::new("Browser"),
        DEVICE.into(),
        json!({"mode":"verify","step":{"button":"home"}}).to_string(),
        token.clone(),
        || true,
    ));
    tokio::time::timeout(Duration::from_secs(3), async {
        while harness.feed.finished().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    token.cancel();
    assert!(matches!(
        running.await.unwrap(),
        Err(ToolFailure::Cancelled)
    ));
    drop(lock);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn clear_checks_control_again_after_approval_and_lock_wait() {
    let harness = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let lock = harness.host.locks.lock(DEVICE).await;
    let allowed = Arc::new(AtomicBool::new(true));
    let access = allowed.clone();
    let running = tokio::spawn(replay(
        harness.host.clone(),
        AgentClient::new("Browser"),
        DEVICE.into(),
        json!({"mode":"verify","step":{"clear_state":"com.example.Notes"}}).to_string(),
        CancellationToken::new(),
        move || access.load(Ordering::Acquire),
    ));
    common::eventually(|| !harness.approvals.asked_titles().is_empty()).await;
    allowed.store(false, Ordering::Release);
    drop(lock);
    assert!(matches!(
        running.await.unwrap(),
        Err(ToolFailure::Cancelled)
    ));
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn cancelled_clear_withdraws_the_prompt_without_a_late_delete() {
    let harness = Harness::new(vec![None]);
    let cancel = CancellationToken::new();
    let running = tokio::spawn(replay(
        harness.host.clone(),
        AgentClient::new("Browser"),
        DEVICE.into(),
        json!({"mode":"match","step":{"clear_state":"com.example.Notes"}}).to_string(),
        cancel.clone(),
        || true,
    ));
    common::eventually(|| !harness.approvals.asked_titles().is_empty()).await;
    cancel.cancel();
    assert!(matches!(
        running.await.unwrap(),
        Err(ToolFailure::Cancelled)
    ));
    common::eventually(|| harness.approvals.withdrawn.load(Ordering::Acquire) == 1).await;
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn a_link_in_a_web_view_taps_by_its_label() {
    let harness = Harness::new(vec![]);
    let screen = Rect::new(0.0, 0.0, 402.0, 874.0);
    let text =
        UiElement::new("StaticText", Rect::new(24.0, 300.0, 120.0, 22.0)).label("Read the terms");
    let link = UiElement::new("Link", Rect::new(20.0, 296.0, 140.0, 30.0))
        .label("Read the terms")
        .children(vec![text.clone()]);
    harness.phone().set_ui_tree(
        UiElement::new("Application", screen)
            .children(vec![UiElement::new("WebView", screen).children(vec![link])]),
    );
    // WebKit answers a hit test with the text inside the link.
    harness
        .phone()
        .set_hit_test(move |_| Ok(Some(text.clone())));
    let result = report(
        &harness,
        json!({"mode":"match","step":{"tap":{"role":"link","label":"Read the terms"}}}),
    )
    .await;
    assert_eq!(result["status"], "passed", "{result}");
    assert_eq!(harness.phone().touches().len(), 2);
    let none = report(
        &harness,
        json!({"mode":"match","step":{"tap":{"role":"link","label":"Read the policy"}}}),
    )
    .await;
    assert_eq!(none["status"], "failed", "{none}");
    assert_eq!(harness.phone().touches().len(), 2);
}

#[tokio::test]
async fn typing_into_a_page_with_no_focused_field_fails_instead_of_passing() {
    let harness = Harness::new(vec![]);
    let screen = Rect::new(0.0, 0.0, 402.0, 874.0);
    let field = UiElement::new("TextField", Rect::new(20.0, 200.0, 200.0, 40.0))
        .identifier("name")
        .value("");
    let page = |field: UiElement| {
        UiElement::new("Application", screen).children(vec![
            UiElement::new("WebView", screen).children(vec![field]),
        ])
    };
    let step = json!({"mode":"match","step":{"type":{"secret":"INPUT_1"}},"input":"fake-input"});

    harness.phone().set_ui_tree(page(field.clone()));
    let result = report(&harness, step.clone()).await;
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["kind"], "environment");
    assert_eq!(
        result["message"],
        "No field in the page took the typed text. Tap the field before typing into it."
    );
    assert_eq!(result["reason"], "typing-unfocused");
    assert!(!result.to_string().contains("fake-input"));

    // Where the text could have arrived unseen, the step is not refused: a field that hides its
    // value, a page whose read lists no field, and a field that already shows the text.
    for unsure in [
        page(UiElement::new("SecureTextField", field.frame).value("")),
        page(UiElement::new("StaticText", field.frame).label("Loading")),
        page(field.clone().value("Fake Input")),
    ] {
        harness.phone().set_ui_tree(unsure);
        let passed = report(&harness, step.clone()).await;
        assert_eq!(passed["status"], "passed", "{passed}");
    }

    harness
        .phone()
        .set_ui_tree(page(field.traits(&["focused"])));
    let focused = report(&harness, step.clone()).await;
    assert_eq!(focused["status"], "passed", "{focused}");

    // Outside a page a field that hides its value proves nothing either way, so it stays a warning.
    harness
        .phone()
        .set_ui_tree(
            UiElement::new("Application", screen).children(vec![UiElement::new(
                "Button",
                Rect::new(20.0, 300.0, 100.0, 40.0),
            )]),
        );
    let native = report(&harness, step).await;
    assert_eq!(native["status"], "passed", "{native}");
}
