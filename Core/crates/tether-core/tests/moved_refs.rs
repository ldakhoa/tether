//! Refs read before the on-screen keyboard came up and moved a form: a tap or a fill by such a ref
//! touches the element at its new place only when the live screen still has exactly that element,
//! holding still where it now is. Everything else is refused before any touch.

mod common;

use std::sync::{Arc, Mutex};

use common::Harness;
use serde_json::{Value, json};
use tether_core::keyboard::keystrokes_for;
use tether_core::model::{HidKey, KeyPhase, Point, Rect, TouchPhase, UiElement};
use tether_core::testing::{FakeEvent, FakeSession};
use tether_core::tools::{ToolFailure, reach};

/// How far the keyboard pushes the form up.
const LIFT: f64 = -267.0;

fn field(role: &str, label: &str, identifier: &str, y: f64) -> UiElement {
    UiElement::new(role, Rect::new(20.0, y, 362.0, 44.0))
        .label(label)
        .identifier(identifier)
}

/// A sign-in form `shift` points below where it starts, with a keyboard when `keyboard`.
fn form(shift: f64, keyboard: bool) -> UiElement {
    let mut children = vec![
        UiElement::new("StaticText", Rect::new(20.0, 560.0 + shift, 362.0, 30.0)).label("Welcome"),
        field("TextField", "Email", "email", 646.0 + shift),
        field("SecureTextField", "Password", "password", 710.0 + shift),
        UiElement::new("Button", Rect::new(20.0, 776.0 + shift, 362.0, 50.0))
            .label("Sign in")
            .identifier("sign_in"),
    ];
    if keyboard {
        children.extend(keys());
    }
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
        .label("Sample")
        .children(children)
}

fn keys() -> Vec<UiElement> {
    let mut keys: Vec<UiElement> = "qwertyuiop"
        .chars()
        .enumerate()
        .map(|(i, c)| {
            UiElement::new(
                "Button",
                Rect::new(4.0 + 39.0 * i as f64, 640.0, 39.0, 54.0),
            )
            .label(c.to_string())
        })
        .collect();
    keys.push(UiElement::new("Button", Rect::new(348.0, 698.0, 51.0, 54.0)).label("delete"));
    keys.push(UiElement::new("Button", Rect::new(103.0, 752.0, 187.0, 54.0)).label("space"));
    keys
}

fn deepest(tree: &UiElement, point: Point) -> Option<UiElement> {
    tree.flattened()
        .into_iter()
        .skip(1)
        .rev()
        .find(|element| element.frame.contains(point))
        .cloned()
}

/// Shows `tree` and answers hit tests from it: the deepest element under the point.
struct Screen {
    phone: Arc<FakeSession>,
    shown: Arc<Mutex<UiElement>>,
}

impl Screen {
    fn new(host: &Harness, tree: UiElement) -> Self {
        let phone = host.phone();
        let shown = Arc::new(Mutex::new(tree.clone()));
        phone.set_ui_tree(tree);
        let current = shown.clone();
        phone.set_hit_test(move |point| {
            let tree = current.lock().unwrap().clone();
            Ok(deepest(&tree, point))
        });
        Self { phone, shown }
    }

    fn show(&self, tree: UiElement) {
        *self.shown.lock().unwrap() = tree.clone();
        self.phone.set_ui_tree(tree);
    }

    fn began(&self) -> Vec<Point> {
        self.phone
            .touches()
            .into_iter()
            .filter(|(phase, _)| *phase == TouchPhase::Began)
            .map(|(_, point)| point)
            .collect()
    }
}

/// The refs a snapshot gives the email field, the password field and the button.
async fn refs(host: &Harness) -> (String, String, String) {
    let text = host
        .text("describe_ui", json!({"refs": true, "format": "json"}))
        .await;
    let snapshot: Value = serde_json::from_str(&text).unwrap();
    let find = |identifier: &str| {
        snapshot["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["identifier"] == identifier)
            .unwrap()["ref"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    (find("email"), find("password"), find("sign_in"))
}

fn centre(y: f64, height: f64) -> Point {
    Point::new(201.0, y + height / 2.0)
}

#[tokio::test]
async fn a_tap_by_ref_reaches_the_element_where_the_keyboard_moved_it() {
    let host = Harness::new(vec![]);
    let screen = Screen::new(&host, form(0.0, false));
    let (_, password, sign_in) = refs(&host).await;
    screen.show(form(LIFT, true));
    let text = host.text("tap", json!({"ref": password})).await;
    assert!(text.contains(&format!("Tapped {password} ")), "{text}");
    let text = host.text("tap", json!({"ref": sign_in})).await;
    assert!(text.contains(&format!("Tapped {sign_in} ")), "{text}");
    assert_eq!(
        screen.began(),
        vec![centre(710.0 + LIFT, 44.0), centre(776.0 + LIFT, 50.0)]
    );
}

#[tokio::test]
async fn an_element_still_moving_is_refused_with_what_to_do_next() {
    let host = Harness::new(vec![]);
    let screen = Screen::new(&host, form(0.0, false));
    let (_, password, _) = refs(&host).await;
    // Every read finds the form somewhere else: the keyboard is still animating in.
    screen.phone.show_ui_trees_first(
        (1..=6)
            .map(|step| form(-40.0 * step as f64, true))
            .collect(),
    );
    screen.show(form(LIFT, true));
    let failure = host
        .call("tap", json!({"ref": password}))
        .await
        .unwrap_err();
    assert_eq!(failure, ToolFailure::Failed(reach::UNSTABLE.into()));
    assert!(reach::UNSTABLE.contains("describe_ui with refs=true"));
    assert!(screen.began().is_empty());
}

#[tokio::test]
async fn a_moved_ref_is_refused_when_its_element_is_ambiguous_gone_or_disabled() {
    // A second password field right after the first: nothing tells the two apart any more. (One
    // that appears elsewhere leaves the first between the same neighbours, which still name it.)
    let mut twice = form(LIFT, true);
    twice
        .children
        .insert(3, field("SecureTextField", "Password", "password", 600.0));
    let mut disabled = form(LIFT, true);
    disabled.children[2].is_enabled = false;
    let other = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
        .label("Sample")
        .children(vec![
            UiElement::new("StaticText", Rect::new(20.0, 80.0, 362.0, 30.0)).label("Listings"),
            UiElement::new("Button", Rect::new(20.0, 443.0, 362.0, 44.0)).label("Book"),
        ]);
    for (tree, expected) in [
        (twice, "stale_ref:"),
        (other, "stale_ref:"),
        (disabled, reach::DISABLED),
    ] {
        let host = Harness::new(vec![]);
        let screen = Screen::new(&host, form(0.0, false));
        let (_, password, _) = refs(&host).await;
        screen.show(tree);
        let failure = host
            .call("tap", json!({"ref": password}))
            .await
            .unwrap_err()
            .to_string();
        assert!(failure.starts_with(expected), "{failure}");
        assert!(screen.began().is_empty());
    }
}

/// The keys a fill typed, as text, with `⌫` for a delete.
fn typed(events: &[FakeEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            FakeEvent::Key(key, KeyPhase::Down) if *key == HidKey::DELETE_BACKWARD => Some('⌫'),
            FakeEvent::Key(key, KeyPhase::Down) => ('a'..='z').find(|letter| {
                keystrokes_for(&letter.to_string()).is_some_and(|strokes| strokes[0].key == *key)
            }),
            FakeEvent::Touch(TouchPhase::Began, _) => Some('|'),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn fill_by_refs_types_into_both_fields_after_the_keyboard_moved_the_second() {
    let host = Harness::new(vec![]);
    let screen = Screen::new(&host, form(0.0, false));
    let (email, password, _) = refs(&host).await;
    // Touching the email field brings the keyboard up and lifts the form.
    screen.phone.set_trees_after_touches(vec![form(LIFT, true)]);
    let phone = Arc::downgrade(&screen.phone);
    screen.phone.set_hit_test(move |point| {
        let touched = phone
            .upgrade()
            .is_some_and(|phone| !phone.touches().is_empty());
        let tree = if touched {
            form(LIFT, true)
        } else {
            form(0.0, false)
        };
        Ok(deepest(&tree, point))
    });
    let text = host
        .text(
            "fill",
            json!({"fields": [{"ref": email, "text": "ab"}, {"ref": password, "text": "cd"}]}),
        )
        .await;
    assert_eq!(
        text,
        format!(
            "Filled {email} TextField \"Email\" with \"ab\".\nFilled {password} SecureTextField \"Password\" with hidden text."
        )
    );
    assert_eq!(
        screen.began(),
        vec![centre(646.0, 44.0), centre(710.0 + LIFT, 44.0)]
    );
    // A secure field never shows what it holds, so it is cleared first.
    let keys = typed(&screen.phone.events());
    assert!(keys.starts_with("|ab|"), "{keys}");
    assert!(keys.ends_with("⌫cd"), "{keys}");
}

#[tokio::test]
async fn fill_by_ref_refuses_a_disabled_or_unconfirmed_field_before_touching_it() {
    let host = Harness::new(vec![]);
    let screen = Screen::new(&host, form(0.0, false));
    let (email, _, _) = refs(&host).await;
    let mut disabled = form(0.0, false);
    disabled.children[1].is_enabled = false;
    screen.show(disabled);
    let failure = host
        .call("fill", json!({"fields": [{"ref": email, "text": "ab"}]}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        failure,
        format!("Could not fill field 1 ({email}): {}", reach::DISABLED)
    );
    // No ref from this device was ever issued under that name.
    let failure = host
        .call("fill", json!({"fields": [{"ref": "@e999", "text": "ab"}]}))
        .await
        .unwrap_err()
        .to_string();
    assert!(failure.contains("unknown_ref: @e999"), "{failure}");
    assert!(
        screen.phone.events().is_empty(),
        "{:?}",
        screen.phone.events()
    );
}

#[tokio::test]
async fn a_misspelled_device_or_app_argument_is_refused_before_anything_is_done() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    for (tool, arguments, meant) in [
        (
            "tap",
            json!({"device_id": "FAKE-IPHONE", "x": 1, "y": 1}),
            "device",
        ),
        (
            "tap",
            json!({"deviceId": "FAKE-IPHONE", "x": 1, "y": 1}),
            "device",
        ),
        ("describe_ui", json!({"Device": "FAKE-IPHONE"}), "device"),
        (
            "launch_app",
            json!({"bundleId": "com.example.app"}),
            "bundle_id",
        ),
        (
            "launch_app",
            json!({"BUNDLE_ID": "com.example.app"}),
            "bundle_id",
        ),
        (
            "tap",
            json!({"x": 1, "y": 1, "returnUi": true}),
            "return_ui",
        ),
    ] {
        let failure = host.call(tool, arguments.clone()).await.unwrap_err();
        let key = arguments
            .as_object()
            .unwrap()
            .keys()
            .find(|key| !["x", "y"].contains(&key.as_str()))
            .unwrap()
            .clone();
        assert_eq!(
            failure,
            ToolFailure::Invalid(format!(
                "{tool}: unknown argument {key:?}; the argument is \"{meant}\". Nothing was done."
            ))
        );
    }
    assert!(phone.events().is_empty(), "{:?}", phone.events());
    // Other unknown arguments are still ignored.
    host.text("tap", json!({"x": 1, "y": 1, "reason": "test"}))
        .await;
}
