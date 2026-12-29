//! Replacement through the tool session, with a form whose values survive the next tap.
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::json;
use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
use tether_core::keyboard::KeyboardLayout;
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceError, DeviceResult, HidKey, KeyPhase, Keystroke, Point,
    Rect, TouchPhase, UiElement,
};
use tether_core::testing::{FakeBackend, FakeEvent, FakeSession};

struct Form {
    phone: Arc<FakeSession>,
    selected: AtomicBool,
    lose_reply: bool,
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
        self.phone.check_auto_replacement(text).await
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

fn form(lose_reply: bool) -> (Harness, Arc<FakeSession>) {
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
        lose_reply,
    });
    let harness = Harness::with(vec![], |host| {
        host.registry = DeviceRegistry::new(vec![Arc::new(Backend(form))]);
        host.command_timeout = Some(Duration::from_secs(10));
    });
    (harness, phone)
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
    let (h, phone) = form(false);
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
        let (h, phone) = form(false);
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
    let (h, phone) = form(true);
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
