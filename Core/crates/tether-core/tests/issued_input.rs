//! A handover before the first input stops the call. After input, a late answer
//! can acknowledge delivery but must leave the screen and the outcome out.
mod common;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceResult, Point, Rect, TouchPhase, TouchPoint, UiElement,
};
use tether_core::orientation::DeviceOrientation;
use tether_core::prompts::fake::FakePromptHost;
use tether_core::prompts::{
    Prompt, PromptAnswer, PromptButton, PromptError, PromptHost, PromptResult,
};
use tether_core::testing::{FakeBackend, FakeEvent, FakeSession};
use tether_core::tools::{ToolFailure, ToolHost, ToolOutput};
use tokio::time::sleep;

const DEVICE: &str = "FAKE-IPHONE";
const TAKEN: &str = "is in use by Someone";
const PRIVATE: &str = "Private label";

struct Fixture {
    h: Harness,
    holds: Arc<FakeDeviceHolds>,
}

impl Fixture {
    fn new(configure: impl FnOnce(&mut ToolHost)) -> Self {
        let holds = Arc::new(FakeDeviceHolds::default());
        let h = Harness::with(vec![], |host| {
            host.holds = Some(holds.clone());
            configure(host);
        });
        h.session.keep_to_device_holds();
        Self { h, holds }
    }

    async fn run(
        &self,
        batch: bool,
        tool: &str,
        args: Value,
        take: bool,
    ) -> Result<ToolOutput, ToolFailure> {
        let (tool, mut request) = if batch {
            (
                "batch",
                json!({"steps":[{"tool":tool,"arguments":args}],"return_ui":args["return_ui"] == true}),
            )
        } else {
            (tool, args)
        };
        request["device"] = json!(DEVICE);
        let change = async {
            if take {
                sleep(Duration::from_millis(600)).await;
                self.holds.hold_for_person(DEVICE);
            }
        };
        let (reply, ()) = tokio::join!(self.h.call(tool, request), change);
        reply
    }
}

fn screen(element: UiElement) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![element])
}

fn inputs(phone: &FakeSession) -> usize {
    phone
        .events()
        .iter()
        .filter(|event| {
            matches!(
                event,
                FakeEvent::Touch(TouchPhase::Began, _) | FakeEvent::Terminate(_)
            )
        })
        .count()
}

fn check_before_input(result: Result<ToolOutput, ToolFailure>, take: bool, phone: &FakeSession) {
    assert_eq!(inputs(phone), usize::from(!take), "{result:?}");
    if take {
        let text = match result {
            Err(ToolFailure::Failed(reason)) => reason,
            Ok(output) if output.is_error => output.joined_text(),
            other => panic!("expected the holder's refusal, got {other:?}"),
        };
        assert!(
            text.contains(TAKEN) && !text.contains("not shown"),
            "{text}"
        );
    } else {
        assert!(!result.unwrap().is_error);
    }
}

fn withheld(output: ToolOutput) -> String {
    let text = output.joined_text();
    assert!(
        output.is_error && text.contains(TAKEN) && !text.contains(PRIVATE),
        "{text}"
    );
    text
}

// Without a display stream the gesture must read the screen to learn its size.
#[derive(Clone)]
struct SlowDisplay {
    phone: Arc<FakeSession>,
    slow_open: bool,
}

fn slow_display(slow_open: bool) -> (Fixture, Arc<FakeSession>) {
    let phone = FakeBackend::new().fake_session(DEVICE).unwrap();
    let f = Fixture::new(|host| {
        host.registry = DeviceRegistry::new(vec![Arc::new(SlowDisplay {
            phone: phone.clone(),
            slow_open,
        })]);
    });
    (f, phone)
}

#[async_trait]
impl DeviceBackend for SlowDisplay {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(vec![self.device()])
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        assert_eq!(id, DEVICE);
        if self.slow_open {
            sleep(Duration::from_secs(2)).await;
        }
        Ok(Arc::new(self.clone()))
    }
}

#[async_trait]
impl DeviceSession for SlowDisplay {
    fn device(&self) -> DeviceDescriptor {
        self.phone.device()
    }

    fn capabilities(&self) -> Capabilities {
        self.phone.capabilities()
    }

    fn orientation(&self) -> DeviceOrientation {
        self.phone.orientation()
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        self.phone.send_touch(phase, at).await
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        sleep(Duration::from_secs(2)).await;
        self.phone.ui_tree().await
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        self.phone.send_touches(touches).await
    }
}

async fn point_tap_after_setup(slow_open: bool) {
    for batch in [false, true] {
        for take in [false, true] {
            let (f, phone) = slow_display(slow_open);
            if !slow_open {
                // Mapping the tap to native coordinates needs the tree when display info is missing.
                phone.set_orientation(DeviceOrientation::LandscapeLeft);
            }
            let result = f.run(batch, "tap", json!({"x": 14, "y": 38}), take).await;
            assert_eq!(phone.tree_reads(), usize::from(!slow_open));
            check_before_input(result, take, &phone);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn point_tap_checks_control_after_opening_a_slow_session() {
    point_tap_after_setup(true).await;
}

#[tokio::test(start_paused = true)]
async fn point_tap_checks_control_after_measuring_a_turned_screen() {
    point_tap_after_setup(false).await;
}

#[tokio::test(start_paused = true)]
async fn a_gesture_checks_the_holder_after_reading_the_display() {
    for batch in [false, true] {
        for take in [false, true] {
            let (f, phone) = slow_display(false);
            let result = f.run(batch, "gesture", json!({"kind":"tap"}), take).await;
            assert_eq!(phone.tree_reads(), 1);
            check_before_input(result, take, &phone);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn termination_checks_the_holder_after_waiting_for_the_last_touch() {
    for batch in [false, true] {
        for take in [false, true] {
            let f = Fixture::new(|_| {});
            let phone = f.h.phone();
            phone.set_display_moving_for(Duration::from_secs(2));
            let result = f
                .run(
                    batch,
                    "terminate_app",
                    json!({"bundle_id":"com.example.Notes"}),
                    take,
                )
                .await;
            check_before_input(result, take, &phone);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_container_scroll_reports_its_one_swipe() {
    for batch in [false, true] {
        for take in [false, true] {
            let f = Fixture::new(|_| {});
            let phone = f.h.phone();
            phone.set_ui_tree(screen(
                UiElement::new("ScrollArea", Rect::new(20., 100., 200., 300.))
                    .identifier("inbox")
                    .label(PRIVATE),
            ));
            phone.set_touch_delay(Duration::from_millis(60));
            let output = f
                .run(
                    batch,
                    "scroll",
                    json!({"direction":"down","inside":"#inbox"}),
                    take,
                )
                .await
                .unwrap();
            assert_eq!(inputs(&phone), 1, "{output:?}");
            let text = if take {
                withheld(output)
            } else {
                assert!(!output.is_error);
                output.joined_text()
            };
            assert_eq!(
                text.matches("Scrolled down inside the container.").count(),
                1,
                "{text}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_failed_scroll_search_keeps_the_requested_screen_format() {
    for batch in [false, true] {
        let f = Fixture::new(|_| {});
        let phone = f.h.phone();
        phone.set_ui_tree(screen(
            UiElement::new("Button", Rect::new(20., 100., 100., 40.)).label(PRIVATE),
        ));
        phone.set_touch_delay(Duration::from_millis(150));
        let args = json!({"direction":"down","until":"Missing","max_passes":1,"return_ui":true,"format":"json"});
        let output = f.run(batch, "scroll", args, true).await.unwrap();
        assert_eq!(inputs(&phone), 1);
        let text = withheld(output);
        let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
        assert!(value["screen_withheld"].is_string(), "{text}");
        assert!(
            value["action"] == "Sent a scroll for the search."
                && !text.contains("Missing")
                && !text.contains("drag"),
            "{text}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_picker_wait_reports_only_an_actual_tap() {
    for batch in [false, true] {
        for change in [false, true] {
            let f = Fixture::new(|_| {});
            let phone = f.h.phone();
            let wheel = |value: &str| {
                UiElement::new("PickerWheel", Rect::new(105., 160., 60., 220.))
                    .identifier("hours")
                    .label(PRIVATE)
                    .value(value)
            };
            let before = wheel("7");
            let wanted = if change { "8" } else { "7" };
            phone.set_ui_tree(screen(before.clone()));
            phone.set_hit_test_result(Some(wheel(wanted)));
            if change {
                phone.set_hit_sequence(vec![Some(before); 3]);
                phone.set_tree_after_tap(screen(wheel(wanted)));
            }
            let args = json!({"identifier":"hours","value":wanted,
                "wait_for":{"label":"Waiting","timeout_ms":2000},"return_ui":true,"format":"json"});
            let output = f.run(batch, "set_picker_value", args, true).await.unwrap();
            assert_eq!(inputs(&phone), usize::from(change));
            let text = withheld(output);
            let value: Value = serde_json::from_str(&text).unwrap();
            assert!(value["screen_withheld"].is_string(), "{text}");
            assert_eq!(
                value.get("action"),
                change.then(|| json!("Tapped the picker wheel.")).as_ref(),
                "{text}"
            );
            assert!(
                !text.contains("Waiting") && !text.contains("Verified"),
                "{text}"
            );
        }
    }
}

#[derive(Default)]
struct SlowAnswer(FakePromptHost, bool);

#[async_trait]
impl PromptHost for SlowAnswer {
    async fn current(&self, device: &str) -> PromptResult<Option<Prompt>> {
        self.0.current(device).await
    }

    async fn answer(&self, device: &str, choice: &str) -> PromptResult<PromptAnswer> {
        let result = self.0.answer(device, choice).await;
        sleep(Duration::from_secs(2)).await;
        if self.1 {
            return Err(PromptError::StillShowing(result?.prompt));
        }
        result
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_delivered_alert_tap_gets_a_receipt_even_if_the_prompt_stays() {
    for batch in [false, true] {
        for (success, still_showing) in [(false, false), (true, false), (true, true)] {
            let prompts = Arc::new(SlowAnswer(FakePromptHost::default(), still_showing));
            let prompt = Prompt {
                kind: "appAlert".into(),
                permission: None,
                app: None,
                title: Some(PRIVATE.into()),
                message: None,
                needs_person: false,
                buttons: vec![PromptButton {
                    label: PRIVATE.into(),
                    role: "ok".into(),
                    enabled: true,
                }],
            };
            prompts.0.show(DEVICE, prompt.clone());
            prompts.0.then_show(DEVICE, prompt);
            let f = Fixture::new(|host| host.prompts = Some(prompts.clone()));
            let choice = if success { "accept" } else { "missing" };
            let output = f
                .run(batch, "handle_alert", json!({"action":choice}), true)
                .await
                .unwrap();
            let text = withheld(output);
            assert_eq!(prompts.0.answers().len(), 1);
            assert_eq!(
                text.matches("Tapped an alert button.").count(),
                usize::from(success),
                "{text}"
            );
            assert!(!text.contains(choice) && !text.contains("prompt"), "{text}");
        }
    }
}

fn slider(value: &str) -> UiElement {
    screen(
        UiElement::new("Slider", Rect::new(20., 100., 300., 30.))
            .identifier("volume")
            .label(PRIVATE)
            .value(value),
    )
}

#[tokio::test(start_paused = true)]
async fn a_late_slider_verification_reports_only_an_actual_drag() {
    for batch in [false, true] {
        for change in [false, true] {
            let (f, phone) = if change {
                let f = Fixture::new(|_| {});
                let phone = f.h.phone();
                phone.show_ui_trees_first(vec![slider("25%")]);
                phone.set_touch_delay(Duration::from_millis(60));
                (f, phone)
            } else {
                slow_display(false)
            };
            phone.set_ui_tree(slider("75%"));
            let args = json!({"identifier":"volume","value":75});
            let output = f.run(batch, "set_slider", args, true).await.unwrap();
            assert_eq!(inputs(&phone), usize::from(change));
            let text = withheld(output);
            assert_eq!(
                text.matches("Dragged the slider.").count(),
                usize::from(change),
                "{text}"
            );
            assert!(
                !text.contains("75%") && !text.contains("Verified"),
                "{text}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_slider_checks_again_before_a_corrective_drag() {
    for batch in [false, true] {
        for take in [false, true] {
            let f = Fixture::new(|_| {});
            let phone = f.h.phone();
            phone.show_ui_trees_first(vec![slider("25%"), slider("65%")]);
            phone.set_ui_tree(slider("75%"));
            let args = json!({"identifier":"volume","value":75});
            let output = f.run(batch, "set_slider", args, take).await.unwrap();
            assert_eq!(inputs(&phone), if take { 1 } else { 2 }, "{output:?}");
            if take {
                let text = withheld(output);
                assert_eq!(text.matches("Dragged the slider.").count(), 1);
                assert!(!text.contains("65%") && !text.contains("75%"), "{text}");
            } else {
                assert!(!output.is_error && output.joined_text().contains("Verified"));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn each_picker_tap_needs_the_hold_after_the_previous_row_settles() {
    for batch in [false, true] {
        for take in [false, true] {
            let f = Fixture::new(|_| {});
            let phone = f.h.phone();
            let wheel = |value: &str| {
                UiElement::new("PickerWheel", Rect::new(105., 160., 60., 220.))
                    .identifier("hours")
                    .label(PRIVATE)
                    .value(value)
            };
            phone.set_ui_tree(screen(wheel("7")));
            phone.set_hit_sequence(
                ["7", "7", "7", "8", "8", "8", "8", "9", "9", "9"]
                    .map(|row| Some(wheel(row)))
                    .into(),
            );
            phone.set_tree_after_tap(screen(wheel("9")));
            // Take control at 600 ms, after touch-up and before the second row settles.
            phone.set_touch_delay(Duration::from_millis(220));
            let args = json!({"identifier":"hours","value":"9","return_ui":true,"format":"json"});
            let output = f.run(batch, "set_picker_value", args, take).await.unwrap();
            assert_eq!(inputs(&phone), if take { 1 } else { 2 }, "{output:?}");
            if take {
                let text = withheld(output);
                let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
                assert_eq!(value["action"], "Tapped the picker wheel.", "{text}");
                assert!(value["screen_withheld"].is_string(), "{text}");
                assert!(
                    !text.contains("Verified") && !text.contains("hours"),
                    "{text}"
                );
            } else {
                assert!(!output.is_error, "{output:?}");
                assert!(
                    output.joined_text().contains("Verified picker"),
                    "{output:?}"
                );
            }
        }
    }
}
