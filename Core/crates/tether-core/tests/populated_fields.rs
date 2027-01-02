//! Replacement through the tool session, with a form whose values survive the next tap.
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::json;
use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession, ReplacementTarget};
use tether_core::keyboard::KeyboardLayout;
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceError, DeviceResult, HidKey, KeyPhase, Keystroke, Point,
    Rect, TouchPhase, UiElement,
};
use tether_core::testing::{FakeBackend, FakeEvent, FakeSession};

struct Form {
    phone: Arc<FakeSession>,
    selected: AtomicBool,
    attempts: AtomicUsize,
    app_edits: AtomicUsize,
    redirect: AtomicBool,
    redirect_at_dispatch: AtomicBool,
    lose_reply: bool,
}

fn focused_field(tree: &UiElement) -> DeviceResult<usize> {
    tree.children
        .iter()
        .position(|field| field.traits.iter().any(|t| t == "focused"))
        .ok_or_else(|| DeviceError::OperationFailed("Nothing has keyboard focus.".into()))
}

fn move_focus(tree: &mut UiElement) {
    tree.children[0].traits.clear();
    tree.children[1].traits.push("focused".into());
}

#[async_trait]
impl DeviceSession for Form {
    fn device(&self) -> DeviceDescriptor {
        self.phone.device()
    }

    fn capabilities(&self) -> Capabilities {
        self.phone.capabilities()
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        self.phone.ui_tree().await
    }

    async fn tap(&self, point: Point) -> DeviceResult<()> {
        self.phone.tap(point).await?;
        let mut tree = self.ui_tree().await?;
        for field in &mut tree.children {
            field.traits.clear();
            if field.frame.contains(point) {
                field.traits.push("focused".into());
            }
        }
        self.phone.set_ui_tree(tree);
        self.selected.store(false, Ordering::Relaxed);
        Ok(())
    }

    async fn check_auto_replacement(&self, text: &str) -> DeviceResult<()> {
        if matches!(text, "é0" | "Đặng") {
            return Ok(());
        }
        self.phone.check_auto_replacement(text).await
    }

    async fn auto_replacement_target(&self, text: &str) -> DeviceResult<Option<ReplacementTarget>> {
        self.check_auto_replacement(text).await?;
        let mut tree = self.ui_tree().await?;
        let target = if matches!(text, "é0" | "Đặng") {
            Some(ReplacementTarget {
                process_id: 42,
                focus: format!("field-{}", focused_field(&tree)?),
            })
        } else {
            None
        };
        if self.redirect.swap(false, Ordering::Relaxed) {
            move_focus(&mut tree);
            self.phone.set_ui_tree(tree);
        }
        Ok(target)
    }

    async fn replace_text_in_app(&self, text: &str, target: ReplacementTarget) -> DeviceResult<()> {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        let mut tree = self.ui_tree().await?;
        if self.redirect_at_dispatch.swap(false, Ordering::Relaxed) {
            move_focus(&mut tree);
            self.phone.set_ui_tree(tree.clone());
        }
        let index = focused_field(&tree)?;
        if target.process_id != 42 || target.focus != format!("field-{index}") {
            return Err(DeviceError::OperationFailed("Field focus changed.".into()));
        }
        self.app_edits.fetch_add(1, Ordering::Relaxed);
        if text == "é0" {
            return Err(DeviceError::OperationFailed("App refused the edit.".into()));
        }
        tree.children[index].value = Some(text.into());
        self.phone.set_ui_tree(tree);
        Ok(())
    }

    async fn press(&self, stroke: Keystroke) -> DeviceResult<()> {
        // Model a device that knows when nothing has keyboard focus.
        let mut tree = self.ui_tree().await?;
        let field = tree
            .children
            .iter_mut()
            .find(|field| !field.traits.is_empty())
            .ok_or_else(|| DeviceError::OperationFailed("Nothing has keyboard focus.".into()))?;
        self.phone.press(stroke).await?;
        let select_all = KeyboardLayout::Us.select_all(self.device().platform);
        let selected = self.selected.swap(stroke == select_all, Ordering::Relaxed);
        if selected && stroke == Keystroke::plain(HidKey::DELETE_BACKWARD) {
            field.value = Some(String::new());
            self.phone.set_ui_tree(tree);
        }
        Ok(())
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        self.phone.type_text(text).await?;
        if self.lose_reply {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

struct Backend(Arc<Form>);

#[async_trait]
impl DeviceBackend for Backend {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(vec![self.0.device()])
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        assert_eq!(id, self.0.device().id);
        Ok(self.0.clone())
    }
}

fn form(lose_reply: bool) -> (Harness, Arc<FakeSession>, Arc<Form>) {
    let phone = FakeBackend::new().fake_session("FAKE-IPHONE").unwrap();
    let field = |label: &str, y: f64, value: &str| {
        UiElement::new("TextField", Rect::new(20., y, 300., 40.))
            .label(label)
            .value(value)
    };
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
            field("Name", 100., "old"),
            field("City", 160., "kept"),
            field("Note", 220., "untouched"),
        ]),
    );
    phone.set_refuse_unfocused(true);
    let form = Arc::new(Form {
        phone: phone.clone(),
        selected: AtomicBool::new(false),
        attempts: AtomicUsize::new(0),
        app_edits: AtomicUsize::new(0),
        redirect: AtomicBool::new(false),
        redirect_at_dispatch: AtomicBool::new(false),
        lose_reply,
    });
    let harness = Harness::with(vec![], |host| {
        host.registry = DeviceRegistry::new(vec![Arc::new(Backend(form.clone()))]);
        host.command_timeout = Some(Duration::from_secs(10));
    });
    (harness, phone, form)
}

async fn values(phone: &FakeSession) -> Vec<String> {
    phone
        .ui_tree()
        .await
        .unwrap()
        .children
        .into_iter()
        .map(|field| field.value.unwrap())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_rejected_second_replacement_leaves_its_value_and_reports_only_the_first_edit() {
    let (h, phone, _) = form(false);
    let failure = h
        .call(
            "fill",
            json!({
                "fields":[
                    {"label":"Name","text":"ab"},
                    {"label":"City","text":"東京"},
                    {"label":"Note","text":"x"}
                ],
                "submit":true
            }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        failure.starts_with("Could not fill field 2") && failure.contains("City"),
        "{failure}"
    );
    assert!(
        failure.contains("outside the US keyboard layout"),
        "{failure}"
    );
    assert!(
        failure.ends_with("Filled before it:\nFilled \"Name\" with \"ab\"."),
        "{failure}"
    );
    assert_eq!(values(&phone).await, ["ab", "kept", "untouched"]);
    let events = phone.events();
    let taps: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            FakeEvent::Touch(TouchPhase::Began, p) => Some(*p),
            _ => None,
        })
        .collect();
    assert_eq!(taps, [Point::new(170., 120.), Point::new(170., 180.)]);
    // The second tap is followed by no key at all, including Return.
    assert!(matches!(
        events.last(),
        Some(FakeEvent::Touch(TouchPhase::Ended, _))
    ));
}

#[tokio::test(start_paused = true)]
async fn only_a_focused_field_receives_select_all_delete_and_the_replacement() {
    for route in ["auto", "keys"] {
        let (h, phone, _) = form(false);
        let args = json!({"text":"ab","typing":route,"clear":true});
        let failure = h.call("type_text", args.clone()).await.unwrap_err();
        assert!(
            failure.to_string().contains("Nothing has keyboard focus"),
            "{failure}"
        );
        assert!(phone.events().is_empty());
        assert_eq!(values(&phone).await, ["old", "kept", "untouched"]);
        h.text("tap", json!({"label":"Name"})).await;
        h.text("type_text", args).await;
        assert_eq!(values(&phone).await, ["ab", "kept", "untouched"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_typing_reply_calls_for_a_fresh_read_without_a_second_edit_or_submit() {
    let (h, phone, _) = form(true);
    h.text("tap", json!({"label":"Name"})).await;
    let failure = h
        .call("type_text", json!({"text":"b","clear":true,"submit":true}))
        .await
        .unwrap_err();
    assert!(failure.stopped_at_limit(), "{failure}");
    assert!(
        failure
            .to_string()
            .contains("look at the device before you repeat it")
    );
    let read = h.text("describe_ui", json!({})).await;
    assert!(read.contains("Name") && read.contains("kept"), "{read}");
    assert_eq!(values(&phone).await, ["b", "kept", "untouched"]);
    let keys: Vec<_> = phone
        .events()
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::Key(key, KeyPhase::Down) => Some(key),
            _ => None,
        })
        .collect();
    assert_eq!(
        keys,
        [
            HidKey::LEFT_COMMAND,
            HidKey(4),
            HidKey::DELETE_BACKWARD,
            HidKey(5)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn an_app_can_refuse_an_automatic_replacement_before_any_delete() {
    for tool in ["type_text", "fill"] {
        let (h, phone, app) = form(false);
        h.text("tap", json!({"label":"Name"})).await;
        let initial = phone.events().len();
        let args = |text: &str, submit: bool| {
            if tool == "fill" {
                json!({"fields":[{"label":"Name","text":text,"clear":true}],"submit":submit})
            } else {
                json!({"text":text,"clear":true,"submit":submit})
            }
        };
        let error = h.call(tool, args("é0", true)).await.unwrap_err();
        assert_eq!(values(&phone).await, ["old", "kept", "untouched"]);
        assert!(
            error.to_string().contains("App refused the edit."),
            "{error}"
        );
        assert_eq!(app.app_edits.load(Ordering::Relaxed), 1);
        let reply = h.text(tool, args("Đặng", false)).await;
        if tool == "type_text" {
            assert_eq!(reply, "Replaced the focused field.");
        }
        assert_eq!(values(&phone).await, ["Đặng", "kept", "untouched"]);
        assert_eq!(app.app_edits.load(Ordering::Relaxed), 2);
        // Even a second tap would collapse the existing selection.
        assert_eq!(phone.events().len(), initial);
    }
}

#[tokio::test(start_paused = true)]
async fn a_replacement_in_another_field_still_taps_it_once() {
    let (h, phone, app) = form(false);
    h.text("tap", json!({"label":"Name"})).await;
    h.text("fill", json!({"fields":[{"label":"City","text":"Đặng"}]}))
        .await;
    assert_eq!(values(&phone).await, ["old", "Đặng", "untouched"]);
    assert_eq!(app.app_edits.load(Ordering::Relaxed), 1);
    let touches = phone
        .events()
        .iter()
        .filter(|e| matches!(e, FakeEvent::Touch(TouchPhase::Began, _)))
        .count();
    assert_eq!(touches, 2);
}

#[tokio::test(start_paused = true)]
async fn a_focused_ref_only_avoids_the_tap_while_focus_is_unambiguous() {
    let (h, phone, app) = form(false);
    h.text("tap", json!({"label":"Name"})).await;
    let initial = phone.events().len();
    for ambiguous in [false, true] {
        if ambiguous {
            let mut tree = phone.ui_tree().await.unwrap();
            tree.children[1].traits.push("focused".into());
            phone.set_ui_tree(tree);
        }
        let text = h
            .text("describe_ui", json!({"refs":true,"format":"json"}))
            .await;
        let tree: serde_json::Value = serde_json::from_str(&text).unwrap();
        let field = tree["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["label"] == "Name")
            .unwrap();
        let error = h
            .call("fill", json!({"fields":[{"ref":field["ref"],"text":"é0"}]}))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("App refused the edit."),
            "{error}"
        );
        assert_eq!(values(&phone).await, ["old", "kept", "untouched"]);
        assert_eq!(
            phone.events().len(),
            initial + if ambiguous { 2 } else { 0 }
        );
    }
    assert_eq!(app.app_edits.load(Ordering::Relaxed), 2);
}

#[tokio::test(start_paused = true)]
async fn a_late_focus_change_in_the_same_app_refuses_the_edit_without_retry_or_submit() {
    for (tool, args) in [
        (
            "type_text",
            json!({"text":"Đặng","clear":true,"submit":true}),
        ),
        (
            "fill",
            json!({"fields":[{"label":"Name","text":"Đặng"}],"submit":true}),
        ),
    ] {
        let (h, phone, app) = form(false);
        h.text("tap", json!({"label":"Name"})).await;
        let initial = phone.events().len();
        app.redirect_at_dispatch.store(true, Ordering::Relaxed);
        let error = h.call(tool, args).await.unwrap_err().to_string();
        assert!(error.contains("Field focus changed."));
        assert!(!error.contains("field-0"));
        assert_eq!(app.attempts.load(Ordering::Relaxed), 1);
        assert_eq!(app.app_edits.load(Ordering::Relaxed), 0);
        assert_eq!(phone.events().len(), initial);
        assert_eq!(values(&phone).await, ["old", "kept", "untouched"]);
        assert_eq!(focused_field(&phone.ui_tree().await.unwrap()).unwrap(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_focus_change_in_the_same_process_stops_the_replacement() {
    for text in ["Đặng", "ABC"] {
        let (h, phone, app) = form(false);
        h.text("tap", json!({"label":"Name"})).await;
        let initial = phone.events().len();
        app.redirect.store(true, Ordering::Relaxed);
        let result = h
            .call(
                "fill",
                json!({"fields":[{"label":"Name","text":text}],"submit":true}),
            )
            .await;
        assert_eq!(values(&phone).await, ["old", "kept", "untouched"]);
        assert!(result.unwrap_err().to_string().contains("focus changed"));
        assert_eq!(app.app_edits.load(Ordering::Relaxed), 0);
        assert_eq!(phone.events().len(), initial);
    }
}
