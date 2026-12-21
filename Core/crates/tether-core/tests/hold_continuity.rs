//! A call belongs to the hold that admitted it. A new call can take the free
//! device, even if an earlier request is still waiting to finish.
mod common;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::device_holds::{DeviceHolds, fake::FakeDeviceHolds};
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use tether_core::model::{Rect, TouchPhase, UiElement};

const PHONE: &str = "FAKE-IPHONE";

#[derive(Clone, Default)]
struct Model {
    sends: Arc<AtomicUsize>,
    done: bool,
}

#[async_trait]
impl ModelStarter for Model {
    async fn start(&self, _: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        Ok(Box::new(self.clone()))
    }
}

#[async_trait]
impl Conversation for Model {
    async fn send(&mut self, _: &str) -> Result<(), ModelError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn next(&mut self) -> Result<Piece, ModelError> {
        if self.done {
            return Ok(Piece::End);
        }
        self.done = true;
        Ok(Piece::Text("done \"Finished\"".to_owned()))
    }
}

fn fixture() -> (Harness, Arc<FakeDeviceHolds>, Arc<Model>) {
    let holds = Arc::new(FakeDeviceHolds::default());
    let model = Arc::new(Model::default());
    let h = Harness::with(vec![], |host| {
        host.holds = Some(holds.clone());
        host.goals.set_enabled(true);
        host.goals.set_starter(Some(model.clone()));
    });
    h.session.keep_to_device_holds();
    h.session.identify_software("claude-code");
    h.phone().set_ui_tree(screen("Next"));
    (h, holds, model)
}

fn screen(label: &str) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
        UiElement::new("Button", Rect::new(30., 220., 150., 44.)).label(label),
    ])
}

fn taps(h: &Harness) -> usize {
    h.phone()
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

#[derive(Copy, Clone, Debug)]
enum During {
    SameHold,
    Returned,
    Reclaimed,
}

impl During {
    async fn change(self, holds: &FakeDeviceHolds) {
        assert!(holds.held_by_agents.lock().unwrap().contains(PHONE));
        if !matches!(self, Self::SameHold) {
            assert!(holds.release(PHONE).await);
            holds.hold_for_person(PHONE);
            assert!(holds.held_by_person.lock().unwrap().remove(PHONE));
        }
        if !matches!(self, Self::Returned) {
            // A different local client uses either the original hold or a new one.
            holds.agent_call(PHONE).await.unwrap();
        }
    }

    async fn fresh_tap(self, h: &Harness, holds: &FakeDeviceHolds) {
        // Old work can neither reclaim a free phone nor release a successor's hold.
        assert_eq!(
            holds.held_by_agents.lock().unwrap().contains(PHONE),
            !matches!(self, Self::Returned)
        );
        let count = taps(h);
        h.text("tap", json!({"device":PHONE,"x":55,"y":240})).await;
        assert_eq!(taps(h), count + 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_queued_call_cannot_follow_its_caller_into_a_new_hold() {
    for (tool, request) in [
        ("tap", json!({"device":PHONE,"label":"Next"})),
        (
            "batch",
            json!({"device":PHONE,"steps":[{"tool":"tap","label":"Next"}]}),
        ),
        (
            "run_steps",
            json!({"device":PHONE,"commands":"tap \"Next\""}),
        ),
        (
            "run_goal",
            json!({"device":PHONE,"goal":"Check the next screen"}),
        ),
    ] {
        for during in [During::SameHold, During::Returned, During::Reclaimed] {
            let (h, holds, model) = fixture();
            let turn = h.host.locks.lock(PHONE).await;
            let queued = h.call(tool, request.clone());
            tokio::pin!(queued);
            tokio::select! {
                biased;
                result=&mut queued=>panic!("device turn held: {result:?}"),
                ()=tokio::task::yield_now()=>{}
            }
            during.change(&holds).await;
            drop(turn);
            let result = queued.await;
            let same = matches!(during, During::SameHold);
            assert_eq!(
                taps(&h),
                usize::from(same && tool != "run_goal"),
                "{tool} {during:?} {result:?}"
            );
            assert_eq!(
                model.sends.load(Ordering::SeqCst),
                usize::from(same && tool == "run_goal"),
                "{tool} {during:?} {result:?}"
            );
            if same {
                assert!(!result.unwrap().is_error);
            } else {
                let text = match result {
                    Ok(out) if out.is_error => out.joined_text(),
                    Err(failure) => failure.to_string(),
                    other => panic!("{tool} {during:?} {other:?}"),
                };
                assert!(
                    text.contains("session") && text.contains("ended"),
                    "{tool} {during:?} {text}"
                );
                if tool == "run_goal" {
                    assert!(text.starts_with("Status: taken\n"), "{text}");
                }
            }
            during.fresh_tap(&h, &holds).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_observation_keeps_one_input_after_the_device_was_returned() {
    for batch in [false, true] {
        for during in [During::SameHold, During::Returned, During::Reclaimed] {
            let (h, holds, _) = fixture();
            let args = json!({"label":"Next","return_ui":true,"format":"json","wait_for":{"label":"Continue","timeout_ms":5000}});
            let (tool, request) = if batch {
                (
                    "batch",
                    json!({"device":PHONE,"steps":[{"tool":"tap","arguments":args}],"return_ui":true}),
                )
            } else {
                let mut request = args;
                request["device"] = json!(PHONE);
                ("tap", request)
            };
            let person = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                assert_eq!(taps(&h), 1);
                during.change(&holds).await;
                tokio::time::sleep(Duration::from_millis(950)).await;
                h.phone().set_ui_tree(screen("Continue"));
            };
            let (out, ()) = tokio::join!(h.call(tool, request), person);
            let out = out.unwrap();
            let text = out.joined_text();
            assert_eq!(taps(&h), 1);
            if matches!(during, During::SameHold) {
                assert!(!out.is_error && text.contains("Continue"), "{text}");
            } else {
                assert!(out.is_error, "{tool} {during:?} {text}");
                assert!(!text.contains("Continue") && !text.contains("@e"), "{text}");
                let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
                assert!(
                    value["action"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("Tapped")),
                    "{text}"
                );
                assert!(
                    value["screen_withheld"]
                        .as_str()
                        .is_some_and(|s| s.contains("session") && s.contains("ended")),
                    "{text}"
                );
            }
            during.fresh_tap(&h, &holds).await;
        }
    }
}

async fn change_during_first_touch(h: &Harness, holds: &FakeDeviceHolds, during: During) {
    for _ in 0..400 {
        if taps(h) != 0 {
            during.change(holds).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no first touch");
}

#[tokio::test(start_paused = true)]
async fn a_form_does_not_type_or_press_return_after_the_field_loses_its_grant() {
    use tether_core::testing::FakeEvent;
    for during in [During::SameHold, During::Returned, During::Reclaimed] {
        for path in ["fill", "batch", "run_steps"] {
            let (h, holds, _) = fixture();
            h.phone().set_ui_tree(
                UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
                    UiElement::new("TextField", Rect::new(25., 150., 300., 40.))
                        .label("Name")
                        .value("Old"),
                    UiElement::new("TextField", Rect::new(25., 250., 300., 40.)).label("City"),
                ]),
            );
            let fill = json!({"fields":[{"label":"Name","text":"abc"},{"label":"City","text":"xyz"}],"submit":true});
            let mut args = match path {
                "batch" => json!({"steps":[{"tool":"fill","arguments":fill}]}),
                "run_steps" => json!({"commands":"fill \"Name\" \"abc\"\nfill \"City\" \"xyz\""}),
                _ => fill,
            };
            args["device"] = json!(PHONE);
            let (result, ()) = tokio::join!(
                h.call(path, args),
                change_during_first_touch(&h, &holds, during)
            );
            let out = result.unwrap();
            let same = matches!(during, During::SameHold);
            assert_eq!(
                taps(&h),
                if same { 2 } else { 1 },
                "{path} {during:?} {out:?}"
            );
            assert_eq!(
                h.phone()
                    .events()
                    .iter()
                    .any(|e| matches!(e, FakeEvent::Key(..))),
                same,
                "{out:?}"
            );
            assert_eq!(out.is_error, !same, "{out:?}");
            if !same {
                assert!(out.joined_text().contains("ended"), "{out:?}");
                assert!(!out.joined_text().contains("Old"), "{out:?}");
            }
            during.fresh_tap(&h, &holds).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_scroll_search_finishes_the_drag_but_never_sends_another_after_takeover() {
    use tether_core::testing::FakeScroll;
    for during in [During::SameHold, During::Returned, During::Reclaimed] {
        let (h, holds, _) = fixture();
        h.phone().set_scroll(FakeScroll::new(4000., |offset| {
            let cells = (0..90)
                .map(|i| (i, 100. + 50. * f64::from(i) - offset))
                .filter(|(_, y)| *y > 0. && *y < 850.)
                .map(|(i, y)| {
                    UiElement::new("Cell", Rect::new(0., y, 402., 50.)).label(format!("Row {i}"))
                })
                .collect();
            UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
                UiElement::new("Table", Rect::new(0., 100., 402., 700.)).children(cells),
            ])
        }));
        let args = json!({"device":PHONE,"direction":"down","until":"Row 50","max_passes":20});
        let (out, ()) = tokio::join!(
            h.call("scroll", args),
            change_during_first_touch(&h, &holds, during)
        );
        let out = out.unwrap();
        let same = matches!(during, During::SameHold);
        assert_eq!(taps(&h) > 1, same, "{during:?} {out:?}");
        assert_eq!(h.phone().touches().last().unwrap().0, TouchPhase::Ended);
        assert_eq!(out.is_error, !same, "{out:?}");
        if !same {
            let text = out.joined_text();
            assert!(
                text.contains("Sent a scroll")
                    && text.contains("ended")
                    && !text.contains("Row 50"),
                "{text}"
            );
        }
        during.fresh_tap(&h, &holds).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_hardware_keyboard_pause_cannot_submit_or_continue_typing_on_a_new_hold() {
    use tether_core::{
        model::{HidKey, KeyPhase},
        testing::FakeEvent,
    };
    for during in [During::SameHold, During::Returned, During::Reclaimed] {
        for text in ["abc", "abc\txyz"] {
            let (h, holds, _) = fixture();
            let args = json!({"device":PHONE, "layout":"French","text":text,"submit":true});
            let change = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                during.change(&holds).await;
            };
            let (result, ()) = tokio::join!(h.call("type_text", args), change);
            let out = result.unwrap();
            let same = matches!(during, During::SameHold);
            let keys: Vec<_> = h
                .phone()
                .events()
                .into_iter()
                .filter_map(|e| match e {
                    FakeEvent::Key(key, KeyPhase::Down) => Some(key),
                    _ => None,
                })
                .collect();
            assert_eq!(
                keys.len(),
                if same { text.len() + 1 } else { 3 },
                "{keys:?} {out:?}"
            );
            assert_eq!(keys.contains(&HidKey::RETURN), same);
            assert_eq!(out.is_error, !same, "{out:?}");
            if !same {
                let message = out.joined_text();
                assert!(
                    message.contains("ended")
                        && !message.contains("abc")
                        && !message.contains("xyz"),
                    "{message}"
                );
            }
            during.fresh_tap(&h, &holds).await;
        }
    }
}
