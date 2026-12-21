//! The tools that move around a device the way a person does with one hand: `rotate`,
//! `go_back`, `hide_keyboard` and `toggle_keyboard`.
//!
//! None of them has one answer on every device, so each says what it did (or why it could not):
//!
//! - `rotate` turns a simulator or an Android emulator and reports the orientation it ended in.
//!   Real devices need backend rotation support.
//! - `go_back` is Android's Back key and an Apple TV's Menu button. An iPhone or iPad has no such
//!   key: the way back is the back button in the navigation bar, found in the accessibility
//!   tree, and without one a swipe in from the left edge.
//! - `hide_keyboard` asks Android to hide its keyboard. An iPhone or iPad has no such request,
//!   so it looks for the keyboard in the tree and taps a key that closes it.
//! - `toggle_keyboard` presses the key that shows or hides the on-screen keyboard of an iPhone
//!   or iPad simulator, and reads the tree to say which way it went.
//!
//! `rotate` works on the device's own session. The others run on the upright picture an agent
//! sees, so the points they tap and swipe are the ones `describe_ui` shows.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolOutput};
use crate::device::{DeviceSession, pause};
use crate::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, KeyboardDismissal, Point, Rect,
    Size, UiElement,
};
use crate::orientation::DeviceOrientation;
use crate::upright::UprightSession;

/// What `rotate` was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateTarget {
    To(DeviceOrientation),
    /// A quarter turn counter-clockwise from where the device is.
    Left,
    /// A quarter turn clockwise from where the device is.
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigationCall {
    Rotate(RotateTarget, Option<Duration>),
    GoBack,
    HideKeyboard,
    ToggleKeyboard,
}

// MARK: Catalog entries

impl Tool {
    pub fn is_navigation(self) -> bool {
        matches!(
            self,
            Self::Rotate | Self::GoBack | Self::HideKeyboard | Self::ToggleKeyboard
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::Rotate => "rotate",
        Tool::GoBack => "go_back",
        Tool::HideKeyboard => "hide_keyboard",
        Tool::ToggleKeyboard => "toggle_keyboard",
        other => unreachable!("{other:?} is not a navigation tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::Rotate => "Rotate device",
        Tool::GoBack => "Go back",
        Tool::HideKeyboard => "Hide keyboard",
        Tool::ToggleKeyboard => "Show or hide keyboard",
        other => unreachable!("{other:?} is not a navigation tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::Rotate => {
            "Turn a simulator or an Android emulator to portrait, landscape_left (the top edge points left), landscape_right (the top edge points right) or portrait_upside_down, or a quarter turn from where it is with left or right. Returns the orientation it ended in. Afterwards screenshots, describe_ui and every point you give are in the turned screen, so look before tapping. An app that does not support the orientation stays as it was, and an iPhone never shows its interface upside down. On a real device rotation depends on the connected service or test runner. If unsupported, ask the person with request_user. Folding and unfolding a foldable is not a rotation: use set_device_setting with posture."
        }
        Tool::GoBack => {
            "Go back one screen the way a person would. On Android it presses the Back key and on Apple TV the Menu button. On an iPhone or iPad it taps the back button of the navigation bar when describe_ui shows one, and otherwise swipes in from the left edge of the screen. The result says which of these it did. An app can ignore the gesture or have nothing to go back to, so take a screenshot or call describe_ui afterwards to check where you are."
        }
        Tool::HideKeyboard => {
            "Dismiss the on-screen keyboard and say whether one was showing. Android is asked to hide it. An iPhone or iPad has no such request, so the keyboard is found in the UI tree and its Hide keyboard, Done or return key is tapped; a keyboard whose only key for it is Go, Search, Send or Next is left up, because tapping those submits the field, and the result says so (tap the key yourself if you want that). The result says whether the keyboard is gone."
        }
        Tool::ToggleKeyboard => {
            "Show or hide the on-screen keyboard of an iPhone or iPad simulator, as Toggle Software Keyboard does for a person. A simulator treats the Mac's keyboard as attached, so a focused text field may come up without the on-screen keyboard: this shows it. It is a toggle, so calling it twice leaves the keyboard as it was, and a keyboard only appears while a text field has the focus. The result says whether the keyboard is showing afterwards. Use hide_keyboard to close a keyboard on any device."
        }
        other => unreachable!("{other:?} is not a navigation tool"),
    }
}

/// The names `rotate` takes for `orientation`.
const ROTATE_CHOICES: [&str; 6] = [
    "portrait",
    "landscape_left",
    "landscape_right",
    "portrait_upside_down",
    "left",
    "right",
];

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    let mut required: Vec<&str> = Vec::new();
    if tool == Tool::Rotate {
        required.push("orientation");
        properties.insert(
            "orientation".into(),
            json!({
                "type": "string",
                "description": "Where to turn the device. \"landscape_left\" has the top edge pointing left (a quarter turn counter-clockwise from portrait), \"landscape_right\" has it pointing right. \"left\" and \"right\" turn a quarter from the current orientation instead of to a fixed one.",
                "enum": ROTATE_CHOICES,
            }),
        );
        properties.insert(
            "timeout_ms".into(),
            json!({
                "type": "integer", "minimum": 1, "maximum": 600000,
                "description": "Wait for the requested orientation. Return JSON with before and orientation on confirmation, or fail on timeout. Omit for a description of the immediate result.",
            }),
        );
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

// MARK: Parsing

/// The name `rotate` reports an orientation by.
pub fn orientation_name(orientation: DeviceOrientation) -> &'static str {
    match orientation {
        DeviceOrientation::Portrait => "portrait",
        DeviceOrientation::LandscapeLeft => "landscape_left",
        DeviceOrientation::LandscapeRight => "landscape_right",
        DeviceOrientation::PortraitUpsideDown => "portrait_upside_down",
    }
}

impl NavigationCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        Ok(match tool {
            Tool::Rotate => {
                let Some(choice) = args.choice("orientation", &ROTATE_CHOICES)? else {
                    return Err(args.required_error("orientation"));
                };
                let target = match choice {
                    "portrait" => RotateTarget::To(DeviceOrientation::Portrait),
                    "landscape_left" => RotateTarget::To(DeviceOrientation::LandscapeLeft),
                    "landscape_right" => RotateTarget::To(DeviceOrientation::LandscapeRight),
                    "portrait_upside_down" => {
                        RotateTarget::To(DeviceOrientation::PortraitUpsideDown)
                    }
                    "left" => RotateTarget::Left,
                    _ => RotateTarget::Right,
                };
                let timeout = args
                    .int("timeout_ms", 1, 600_000)?
                    .map(|millis| Duration::from_millis(millis as u64));
                Self::Rotate(target, timeout)
            }
            Tool::GoBack => Self::GoBack,
            Tool::HideKeyboard => Self::HideKeyboard,
            Tool::ToggleKeyboard => Self::ToggleKeyboard,
            other => unreachable!("{other:?} is not a navigation tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Rotate(RotateTarget::To(orientation), _) => {
                format!(
                    "Rotate to {}",
                    orientation_name(*orientation).replace('_', " ")
                )
            }
            Self::Rotate(RotateTarget::Left, _) => "Rotate a quarter turn left".into(),
            Self::Rotate(RotateTarget::Right, _) => "Rotate a quarter turn right".into(),
            Self::GoBack => "Go back".into(),
            Self::HideKeyboard => "Hide keyboard".into(),
            Self::ToggleKeyboard => "Show or hide keyboard".into(),
        }
    }
}

// MARK: Rotate

fn rotate_unsupported(device: &DeviceDescriptor) -> ToolFailure {
    ToolFailure::Failed(format!(
        "{} does not support rotation through the current connection. On a real device, turn it by hand, or ask the person with request_user.",
        device.name
    ))
}

/// Turns the device. Runs on the device's own session, whose orientation is the real one.
pub async fn rotate(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    target: RotateTarget,
    timeout: Option<Duration>,
    before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    sent: impl FnOnce(),
) -> Result<ToolOutput, ToolFailure> {
    let fail = |error| match error {
        DeviceError::Unsupported(_) => rotate_unsupported(device),
        other => ToolFailure::from(other),
    };
    let deadline = timeout.map(|limit| (tokio::time::Instant::now() + limit, limit));
    let read = session.current_orientation();
    let before = match deadline {
        Some((end, _)) => tokio::time::timeout_at(end, read).await.map_err(|_| {
            ToolFailure::Failed("The device did not report its starting orientation.".into())
        })?,
        None => read.await,
    }
    .map_err(fail)?;
    let wanted = match target {
        RotateTarget::To(orientation) => orientation,
        RotateTarget::Left => before.rotated_left(),
        RotateTarget::Right => before.rotated_right(),
    };
    let name = &device.name;
    // A relative turn depends on a fresh starting orientation. Check after that read,
    // and record the request before waiting for confirmation from the device.
    let turn = async {
        before_input().await?;
        session.rotate_to(wanted).await.map_err(fail)?;
        sent();
        Ok::<(), ToolFailure>(())
    };
    if let Some((end, limit)) = deadline {
        let confirm = async {
            if crate::device::current_cancellation().is_some_and(|token| token.is_cancelled()) {
                return Err(ToolFailure::Cancelled);
            }
            if wanted != before {
                turn.await?;
                while session.current_orientation().await.map_err(fail)? != wanted {
                    pause(Duration::from_millis(100)).await?;
                }
            }
            Ok::<(), ToolFailure>(())
        };
        tokio::time::timeout_at(end, confirm).await.map_err(|_| {
            ToolFailure::Failed(format!(
                "The device did not confirm {} within {} ms.",
                orientation_name(wanted),
                limit.as_millis()
            ))
        })??;
        let now = orientation_name(wanted);
        let report = json!({"before":orientation_name(before), "orientation":now});
        return Ok(ToolOutput::text(report.to_string())
            .with_summary(format!("Rotate: {} confirmed", now.replace('_', " "))));
    }
    if wanted == before {
        let held = orientation_name(before);
        return Ok(
            ToolOutput::text(format!("{name} is already {held}; nothing changed."))
                .with_summary(format!("Rotate: already {}", held.replace('_', " "))),
        );
    }
    turn.await?;
    let after = session.current_orientation().await.map_err(fail)?;
    let (was, now) = (orientation_name(before), orientation_name(after));
    let text = if after == wanted {
        format!(
            "Rotated {name} from {was} to {now}. Screenshots and describe_ui now show the turned screen; look before tapping."
        )
    } else {
        format!(
            "Asked {name} to turn from {was} to {}, but it reports {now}. Screenshots and describe_ui show it as it is now.",
            orientation_name(wanted)
        )
    };
    Ok(ToolOutput::text(text).with_summary(format!("Rotate to {}", now.replace('_', " "))))
}

// MARK: Go back

/// A screen taller than this fraction of its height has no navigation bar in the part above it.
const NAVIGATION_BAR_FRACTION: f64 = 0.2;
/// A navigation bar is no taller than this many points, whatever the screen.
const NAVIGATION_BAR_MAX_HEIGHT: f64 = 160.0;

/// The back button of the navigation bar, when the tree shows one.
///
/// UIKit gives that button the identifier `BackButton` and the previous screen's title as its
/// label. A navigation bar built by hand (or by another toolkit) usually labels the button
/// "Back", so a button of that name in the top of the screen counts as well. The toolbar a
/// browser keeps at the bottom has a "Back" button too, which goes back in the page, and is not
/// what is meant.
pub fn find_back_button(tree: &UiElement) -> Option<&UiElement> {
    let screen = tree.frame.size();
    let top = (screen.height * NAVIGATION_BAR_FRACTION).min(NAVIGATION_BAR_MAX_HEIGHT);
    let elements = tree.flattened();
    let usable = |e: &&UiElement| {
        e.is_enabled && e.role.eq_ignore_ascii_case("Button") && e.frame.width > 0.0
    };
    let by_identifier = elements.iter().copied().filter(usable).find(|e| {
        e.identifier
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case("BackButton"))
    });
    by_identifier.or_else(|| {
        elements.iter().copied().filter(usable).find(|e| {
            let named_back = e
                .label
                .as_deref()
                .is_some_and(|label| label.trim().eq_ignore_ascii_case("back"));
            named_back && e.frame.y + e.frame.height <= top + tree.frame.y
        })
    })
}

fn back_unsupported(device: &DeviceDescriptor) -> ToolFailure {
    ToolFailure::Failed(format!(
        "go_back works on Android, Apple TV, iPhone and iPad, and {} is none of them. Use tap, swipe or press_button there.",
        device.name
    ))
}

/// What a screen shows, for telling whether a gesture changed it: every element with a part on
/// screen, in a fixed order. Two reads of one screen can list elements in another order and can
/// differ in what lies beyond the edges, and the status bar's clock changes by itself.
fn screen_signature(tree: &UiElement) -> Vec<String> {
    const STATUS_BAR: f64 = 60.0;
    let screen = tree.frame;
    let mut lines: Vec<String> = tree
        .flattened()
        .into_iter()
        .skip(1)
        .filter(|e| {
            let f = e.frame;
            f.x + f.width > screen.x
                && f.x < screen.x + screen.width
                && f.y + f.height > screen.y + STATUS_BAR
                && f.y < screen.y + screen.height
        })
        .map(|e| {
            format!(
                "{}|{}|{}|{}|{:.0},{:.0},{:.0},{:.0}",
                e.role,
                e.label.as_deref().unwrap_or(""),
                e.value.as_deref().unwrap_or(""),
                e.identifier.as_deref().unwrap_or(""),
                e.frame.x,
                e.frame.y,
                e.frame.width,
                e.frame.height
            )
        })
        .collect();
    lines.sort();
    lines
}

/// How long a screen takes to slide away after the swipe that goes back.
const BACK_SETTLE: Duration = Duration::from_millis(700);

/// `before_input` asks the device's holder again between the read that decides what to touch and
/// the touch (see `Executor::before_input`). `sent` records only a completed input, before
/// any follow-up read. Keep screen labels and the outcome out of its receipt.
pub async fn go_back(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    sent: impl FnOnce(&'static str),
) -> Result<ToolOutput, ToolFailure> {
    let name = &device.name;
    match device.platform {
        DevicePlatform::Android | DevicePlatform::TvOs => {
            session.system_back().await.map_err(|error| match error {
                DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
                    "{name} has no way to go back from here. Use press_button or tap instead."
                )),
                other => ToolFailure::from(other),
            })?;
            let key = if device.platform == DevicePlatform::Android {
                sent("Pressed the Back key.");
                "the Back key"
            } else {
                sent("Pressed the Menu button.");
                "the Menu button"
            };
            Ok(ToolOutput::text(format!(
                "Pressed {key} on {name}. Check the screen: the app may have ignored it, or this was its first screen."
            ))
            .with_summary(format!("Go back with {key}")))
        }
        DevicePlatform::Ios | DevicePlatform::IpadOs => {
            let tree = session.ui_tree().await.map_err(|error| match error {
                DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
                    "go_back needs the UI tree to look for the back button, and {name} cannot give one. Swipe in from the left edge with swipe instead."
                )),
                other => ToolFailure::from(other),
            })?;
            if let Some(button) = find_back_button(&tree) {
                let label = button
                    .label
                    .as_deref()
                    .filter(|label| !label.is_empty())
                    .map(|label| format!(" \"{label}\""))
                    .unwrap_or_default();
                before_input().await?;
                session.tap(button.frame.center()).await?;
                sent("Tapped the navigation bar's back button.");
                return Ok(ToolOutput::text(format!(
                    "Tapped the navigation bar's back button{label} on {name}. Check the screen to see where you are."
                ))
                .with_summary("Go back with the navigation bar's button"));
            }
            // The Home Screen and the Lock Screen have nowhere to go back to, and a swipe there
            // turns a page instead.
            if matches!(session.foreground_app().await, Ok(None)) {
                return Err(ToolFailure::Failed(format!(
                    "No app is in front on {name} (the Home Screen or the Lock Screen is showing), so there is nothing to go back from. Use launch_app to open an app."
                )));
            }
            // No button: the swipe in from the left edge that every navigation stack answers to.
            let size = tree.frame.size();
            let y = tree.frame.y + size.height / 2.0;
            let from = Point::new(tree.frame.x + 2.0, y);
            let to = Point::new(tree.frame.x + size.width * 0.6, y);
            before_input().await?;
            session.swipe(from, to, Duration::from_millis(250)).await?;
            sent("Swiped in from the left edge.");
            pause(BACK_SETTLE).await?;
            let outcome = match session.ui_tree().await {
                Ok(after) if screen_signature(&after) == screen_signature(&tree) => {
                    "Nothing on screen changed, so this screen has nothing to go back to that way: tap its own way out (a Done, Close or Cancel button), or launch_app with terminate_running to start the app over."
                }
                Ok(_) => "The screen changed: check where you are.",
                Err(_) => "Check the screen: an app with nothing to go back to ignores it.",
            };
            Ok(ToolOutput::text(format!(
                "The tree shows no navigation bar back button, so swiped in from the left edge of {name}. {outcome}"
            ))
            .with_summary("Go back with a swipe from the left edge"))
        }
        _ => Err(back_unsupported(device)),
    }
}

// MARK: Hide keyboard

/// What the tree shows of the on-screen keyboard.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardView<'a> {
    pub showing: bool,
    /// A key whose only job is to close the keyboard, with how to name it.
    pub closing_key: Option<(&'a UiElement, &'static str)>,
    /// The enabled key that would submit the field instead (Go, Search, Send…), by name.
    pub submitting_key: Option<String>,
}

/// Identifiers (or labels) of keys only a keyboard has.
const KEYBOARD_MARKERS: [&str; 7] = [
    "space",
    "delete",
    "shift",
    "more",
    "emoji",
    "dictation",
    "next keyboard",
];

/// Names of keys that submit a field, or move on in a form, when pressed.
const SUBMITTING_KEYS: [&str; 10] = [
    "go", "search", "send", "next", "join", "continue", "route", "done", "return", "enter",
];

fn name_of(element: &UiElement) -> String {
    element
        .identifier
        .as_deref()
        .filter(|id| !id.is_empty())
        .or(element.label.as_deref())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

fn label_or_id(element: &UiElement) -> String {
    element
        .label
        .as_deref()
        .filter(|label| !label.is_empty())
        .or(element.identifier.as_deref())
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

/// Looks for the keyboard in the tree, and for the key that closes it.
pub fn inspect_keyboard(tree: &UiElement) -> KeyboardView<'_> {
    let height = tree.frame.height;
    let elements = tree.flattened();
    let buttons: Vec<&UiElement> = elements
        .iter()
        .copied()
        .filter(|e| e.role.eq_ignore_ascii_case("Button"))
        .collect();
    let lower = |e: &UiElement| e.frame.center().y >= tree.frame.y + height * 0.35;
    let markers: std::collections::HashSet<String> = buttons
        .iter()
        .filter(|e| lower(e))
        .flat_map(|e| [name_of(e), label_or_id(e)])
        .filter(|name| KEYBOARD_MARKERS.contains(&name.as_str()))
        .collect();
    // The number pads have a delete key and ten digits, nothing else that is theirs alone.
    let single_characters = buttons
        .iter()
        .filter(|e| lower(e) && label_or_id(e).chars().count() == 1)
        .count();
    let showing = markers.len() >= 2 || (markers.contains("delete") && single_characters >= 9);
    if !showing {
        return KeyboardView {
            showing: false,
            closing_key: None,
            submitting_key: None,
        };
    }
    let enabled_in_lower = |e: &&&UiElement| e.is_enabled && lower(e);
    let closing_key = buttons
        .iter()
        .filter(enabled_in_lower)
        .find_map(|e| {
            let (a, b) = (name_of(e), label_or_id(e));
            let named = |needle: &str| a.contains(needle) || b.contains(needle);
            if named("hide keyboard") || named("dismiss keyboard") {
                Some((*e, "Hide keyboard"))
            } else {
                None
            }
        })
        .or_else(|| {
            buttons
                .iter()
                .filter(enabled_in_lower)
                .find(|e| name_of(e) == "done" || label_or_id(e) == "done")
                .map(|e| (*e, "Done"))
        })
        .or_else(|| {
            buttons
                .iter()
                .filter(enabled_in_lower)
                .find(|e| name_of(e) == "return" || label_or_id(e) == "return")
                .map(|e| (*e, "return"))
        });
    let submitting_key = buttons
        .iter()
        .filter(enabled_in_lower)
        .map(|e| label_or_id(e))
        .find(|name| SUBMITTING_KEYS.contains(&name.as_str()))
        .or_else(|| {
            // A key that exists but is switched off (Go on an empty field) still names the
            // keyboard's action, so the result can say why nothing was tapped.
            buttons
                .iter()
                .filter(|e| lower(e))
                .map(|e| label_or_id(e))
                .find(|name| SUBMITTING_KEYS.contains(&name.as_str()))
        });
    KeyboardView {
        showing,
        closing_key,
        submitting_key,
    }
}

/// How far above the element that holds its keys the keyboard is drawn. On iOS 26 the keyboard's
/// rounded glass starts about 18 points above the frame its container reports, and about 25
/// above its top row of keys; a touch there lands on the keyboard.
const KEYBOARD_EDGE_ABOVE_CONTAINER: f64 = 20.0;
const KEYBOARD_EDGE_ABOVE_KEYS: f64 = 30.0;

/// Where the on-screen keyboard begins, in points from the top, when the tree shows one.
///
/// The element that holds the keys (an unnamed element as wide as the screen that reaches its
/// bottom and contains the keys) gives it; without one, the top row of keys does.
pub fn keyboard_top(tree: &UiElement) -> Option<f64> {
    if !inspect_keyboard(tree).showing {
        return None;
    }
    let screen = tree.frame;
    let lower = |e: &UiElement| e.frame.center().y >= screen.y + screen.height * 0.35;
    let keys: Vec<&UiElement> = tree
        .flattened()
        .into_iter()
        .filter(|e| e.role.eq_ignore_ascii_case("Button") && lower(e))
        .filter(|e| {
            let (name, label) = (name_of(e), label_or_id(e));
            label.chars().count() == 1
                || KEYBOARD_MARKERS.contains(&name.as_str())
                || KEYBOARD_MARKERS.contains(&label.as_str())
        })
        .collect();
    let keys_top = keys.iter().map(|k| k.frame.y).reduce(f64::min)?;
    let container = tree.flattened().into_iter().skip(1).find(|e| {
        let f = e.frame;
        e.label.as_deref().is_none_or(str::is_empty)
            && f.width >= screen.width - 1.0
            && (f.y + f.height - (screen.y + screen.height)).abs() <= 1.0
            && f.y <= keys_top
            && f.y > screen.y + screen.height * 0.25
    });
    Some(match container {
        Some(container) => container.frame.y - KEYBOARD_EDGE_ABOVE_CONTAINER,
        None => keys_top - KEYBOARD_EDGE_ABOVE_KEYS,
    })
}

fn action_key(tree: &UiElement) -> Option<&UiElement> {
    let top = keyboard_top(tree)?;
    let elements = tree.flattened();
    let same_row_as_space = |key: &UiElement| {
        elements.iter().any(|space| {
            space.role.eq_ignore_ascii_case("Button")
                && space.frame.y >= top
                && (name_of(space) == "space" || label_or_id(space) == "space")
                && (space.center().y - key.center().y).abs() < space.frame.height * 0.5
        })
    };
    let mut candidates = elements.iter().copied().filter(|element| {
        let label = label_or_id(element);
        element.role.eq_ignore_ascii_case("Button")
            && element.frame.y >= top
            && element.frame.width > 0.0
            && element.frame.height > 0.0
            && tree.frame.contains(element.center())
            && SUBMITTING_KEYS.contains(&label.as_str())
            && !matches!(label.as_str(), "return" | "enter")
            && same_row_as_space(element)
    });
    let key = candidates.next()?;
    (key.is_enabled && candidates.next().is_none()).then_some(key)
}

fn bounds(rect: Rect) -> [f64; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

fn within(rect: Rect, area: Rect) -> bool {
    rect.width > 0.0
        && rect.height > 0.0
        && rect.x >= area.x
        && rect.y >= area.y
        && rect.x + rect.width <= area.x + area.width
        && rect.y + rect.height <= area.y + area.height
}

fn keyboard_report(
    orientation: DeviceOrientation,
    screen: Size,
    keyboard: Option<Rect>,
    action: Option<Rect>,
) -> Result<ToolOutput, ToolFailure> {
    let display = Rect::new(0.0, 0.0, screen.width, screen.height);
    if !within(display, Rect::new(0.0, 0.0, 32768.0, 32768.0))
        || keyboard.is_some_and(|area| !within(area, display) || area == display)
        || action.is_some_and(|key| !keyboard.is_some_and(|area| within(key, area) && area != key))
    {
        return Err(ToolFailure::Failed(
            "Cannot verify the keyboard bounds.".into(),
        ));
    }
    Ok(ToolOutput::text(
        json!({
            "orientation": orientation_name(orientation),
            "screen": [screen.width, screen.height],
            "keyboard": keyboard.map(bounds),
            "action": action.map(bounds),
        })
        .to_string(),
    ))
}

pub(super) async fn keyboard_geometry(
    native: Arc<dyn DeviceSession>,
    device: &DeviceDescriptor,
) -> Result<ToolOutput, ToolFailure> {
    let orientation = native.orientation();
    let display = native.display_info();
    let report = match (device.kind, device.platform) {
        (DeviceKind::Emulator, DevicePlatform::Android) => {
            let layout = native.ime_layout().await?;
            keyboard_report(orientation, layout.screen, layout.keyboard, layout.action)?
        }
        (DeviceKind::Simulator, DevicePlatform::Ios | DevicePlatform::IpadOs) => {
            let session = UprightSession::wrap(native.clone()).await;
            let tree = session.ui_tree().await?;
            let frame = tree.frame;
            if frame.x != 0.0 || frame.y != 0.0 {
                return Err(ToolFailure::Failed(
                    "Cannot verify the screen bounds.".into(),
                ));
            }
            let keyboard =
                keyboard_top(&tree).map(|top| Rect::new(0.0, top, frame.width, frame.height - top));
            let action = action_key(&tree)
                .filter(|key| matches!(label_or_id(key).as_str(), "done" | "search"))
                .map(|key| key.frame);
            keyboard_report(orientation, frame.size(), keyboard, action)?
        }
        _ => {
            return Err(ToolFailure::Failed(
                "Cannot check this device’s keyboard.".into(),
            ));
        }
    };
    if orientation != native.orientation() || display != native.display_info() {
        return Err(ToolFailure::Failed(
            "The screen changed while checking the keyboard.".into(),
        ));
    }
    Ok(report)
}

/// See [`go_back`] for `before_input`.
pub async fn ime_action(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
) -> Result<ToolOutput, ToolFailure> {
    match (device.kind, device.platform) {
        (DeviceKind::Emulator, DevicePlatform::Android) => session.ime_action().await?,
        (DeviceKind::Simulator, DevicePlatform::Ios | DevicePlatform::IpadOs) => {
            let tree = session.ui_tree().await?;
            let key = action_key(&tree).ok_or_else(|| {
                ToolFailure::Failed("Show the on-screen keyboard with one enabled action key, such as Done, Search or Next.".into())
            })?;
            before_input().await?;
            session.tap(key.center()).await?;
        }
        _ => {
            return Err(ToolFailure::Failed(
                "Keyboard actions require an Android emulator or iPhone or iPad simulator.".into(),
            ));
        }
    }
    Ok(ToolOutput::text("Pressed the keyboard action."))
}

/// How long the screen needs to take the keyboard away before the tree is read again.
const KEYBOARD_SETTLE: Duration = Duration::from_millis(600);

/// See [`go_back`] for `before_input`.
pub async fn hide_keyboard(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    sent: impl FnOnce(&'static str),
) -> Result<ToolOutput, ToolFailure> {
    let name = &device.name;
    match session.hide_keyboard().await {
        Ok(KeyboardDismissal::Hidden) => {
            sent("Sent the keyboard dismissal.");
            return Ok(ToolOutput::text(format!("Hid the keyboard of {name}."))
                .with_summary("Hide keyboard"));
        }
        Ok(KeyboardDismissal::NotShown) => {
            return Ok(ToolOutput::text(format!(
                "No keyboard was showing on {name}; nothing changed."
            ))
            .with_summary("No keyboard was showing"));
        }
        Err(DeviceError::Unsupported(_)) => {}
        Err(other) => return Err(other.into()),
    }
    if !matches!(
        device.platform,
        DevicePlatform::Ios | DevicePlatform::IpadOs
    ) {
        return Err(ToolFailure::Failed(format!(
            "hide_keyboard cannot tell whether {name} shows a keyboard, or close one."
        )));
    }
    let tree = session.ui_tree().await.map_err(|error| match error {
        DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
            "hide_keyboard needs the UI tree to find the keyboard, and {name} cannot give one."
        )),
        other => ToolFailure::from(other),
    })?;
    let keyboard = inspect_keyboard(&tree);
    if !keyboard.showing {
        return Ok(ToolOutput::text(format!(
            "No keyboard is showing on {name}; nothing changed."
        ))
        .with_summary("No keyboard was showing"));
    }
    let Some((key, key_name)) = keyboard.closing_key else {
        let advice = match &keyboard.submitting_key {
            Some(action) => format!(
                "The keyboard is showing, but it has no key that only closes it: its action key is \"{action}\", which would submit the field or move on. I left it alone. Tap that key with tap if submitting is what you want, or tap an empty part of the screen outside the field."
            ),
            None => "The keyboard is showing, but the tree shows no key that closes it. Tap an empty part of the screen outside the field, or press its action key.".into(),
        };
        return Ok(ToolOutput::text(advice).with_summary("The keyboard stays up"));
    };
    before_input().await?;
    session.tap(key.frame.center()).await?;
    sent("Tapped a keyboard dismissal key.");
    pause(KEYBOARD_SETTLE).await?;
    let gone = match session.ui_tree().await {
        Ok(tree) => !inspect_keyboard(&tree).showing,
        Err(_) => false,
    };
    let key_name = if key_name == "return" {
        "return key"
    } else {
        key_name
    };
    if gone {
        Ok(ToolOutput::text(format!(
            "Hid the keyboard of {name} by tapping its {key_name}."
        ))
        .with_summary("Hide keyboard"))
    } else {
        Ok(ToolOutput::text(format!(
            "Tapped the {key_name} of the keyboard on {name}, but the keyboard is still showing. In a field with several lines the return key adds a line; tap outside the field or use the field's own Done button."
        ))
        .with_summary("The keyboard stays up"))
    }
}

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &NavigationCall,
    before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    sent: impl FnOnce(&'static str),
) -> Result<ToolOutput, ToolFailure> {
    match call {
        // `rotate` needs the device's own session, not the upright one this runs on.
        NavigationCall::Rotate(..) => Err(ToolFailure::Failed(
            "rotate runs on the device's own session.".into(),
        )),
        NavigationCall::GoBack => go_back(session, device, before_input, sent).await,
        NavigationCall::HideKeyboard => hide_keyboard(session, device, before_input, sent).await,
        NavigationCall::ToggleKeyboard => {
            toggle_keyboard(session, device, before_input, sent).await
        }
    }
}

// MARK: Toggle keyboard

/// Shows the on-screen keyboard of a simulator if it is hidden, and hides it if it shows.
/// See [`go_back`] for `before_input`: the read before the toggle can take a while too.
pub async fn toggle_keyboard(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    sent: impl FnOnce(&'static str),
) -> Result<ToolOutput, ToolFailure> {
    let name = &device.name;
    let unsupported = || {
        ToolFailure::Failed(format!(
            "toggle_keyboard works on iPhone and iPad simulators only, and {name} is not one. Use hide_keyboard to close a keyboard."
        ))
    };
    if !matches!(
        device.platform,
        DevicePlatform::Ios | DevicePlatform::IpadOs
    ) {
        return Err(unsupported());
    }
    // A screen that cannot be read does not stop the toggle: it only leaves the result unsaid.
    let showing = async || {
        let tree = session.ui_tree().await.ok()?;
        Some(inspect_keyboard(&tree).showing)
    };
    let before = showing().await;
    before_input().await?;
    session
        .toggle_keyboard()
        .await
        .map_err(|error| match error {
            DeviceError::Unsupported(_) => unsupported(),
            other => ToolFailure::from(other),
        })?;
    sent("Toggled the on-screen keyboard.");
    pause(KEYBOARD_SETTLE).await?;
    let (text, summary) = match (before, showing().await) {
        (Some(false), Some(true)) => (
            format!("Showed the on-screen keyboard of {name}."),
            "Show keyboard",
        ),
        (Some(true), Some(false)) => (
            format!("Hid the on-screen keyboard of {name}."),
            "Hide keyboard",
        ),
        (_, Some(true)) => (
            format!("The on-screen keyboard of {name} is showing."),
            "The keyboard is showing",
        ),
        (_, Some(false)) => (
            format!(
                "No on-screen keyboard is showing on {name}. One appears only while a text field has the focus."
            ),
            "No keyboard is showing",
        ),
        (_, None) => (
            format!(
                "Pressed the keyboard toggle of {name}. Its screen could not be read, so look at it to see the keyboard."
            ),
            "Toggle keyboard",
        ),
    };
    Ok(ToolOutput::text(text).with_summary(summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_reads_the_same_whatever_the_order_and_whatever_lies_beyond_it() {
        let at = |label: &str, y: f64| UiElement {
            role: "Button".into(),
            label: Some(label.into()),
            frame: Rect::new(16.0, y, 370.0, 54.0),
            ..UiElement::default()
        };
        let screen = |children: Vec<UiElement>| UiElement {
            role: "Application".into(),
            frame: Rect::new(0.0, 0.0, 402.0, 874.0),
            children,
            ..UiElement::default()
        };
        let first = screen(vec![
            at("9:41", 0.0),
            at("General", 300.0),
            at("Camera", 400.0),
            at("Below", 909.0),
        ]);
        let again = screen(vec![
            at("9:42", 0.0),
            at("Camera", 400.0),
            at("General", 300.0),
        ]);
        assert_eq!(screen_signature(&first), screen_signature(&again));
        let other = screen(vec![at("General", 300.0), at("About", 400.0)]);
        assert_ne!(screen_signature(&first), screen_signature(&other));
    }
    use crate::model::Rect;
    use crate::tools::call::{ParsedCall, ToolCall};
    use crate::ui::ElementQuery;
    use std::path::Path;

    fn parse(tool: &str, args: Value) -> Result<NavigationCall, String> {
        match ParsedCall::parse(
            Tool::from_name(tool).unwrap(),
            args.as_object().unwrap(),
            Path::new("/Users/test"),
        )
        .map(|parsed| parsed.call)
        .map_err(|e| e.to_string())?
        {
            ToolCall::Navigation(call) => Ok(call),
            other => panic!("{other:?}"),
        }
    }

    fn screen(children: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
    }

    fn button(label: &str, identifier: Option<&str>, frame: Rect) -> UiElement {
        let element = UiElement::new("Button", frame).label(label);
        match identifier {
            Some(id) => element.identifier(id),
            None => element,
        }
    }

    /// The keys of the English keyboard as the accessibility tree shows them (iOS 26).
    fn keyboard(action: Option<(&str, bool)>) -> Vec<UiElement> {
        let mut keys: Vec<UiElement> = "qwertyuiopasdfghjklzxcvbnm"
            .chars()
            .enumerate()
            .map(|(i, c)| {
                button(
                    &c.to_string(),
                    None,
                    Rect::new(
                        4.0 + 39.0 * (i % 10) as f64,
                        590.0 + 54.0 * (i / 10) as f64,
                        39.0,
                        54.0,
                    ),
                )
            })
            .collect();
        keys.push(button(
            "shift",
            Some("shift"),
            Rect::new(4.0, 698.0, 51.0, 54.0),
        ));
        keys.push(button(
            "delete",
            Some("delete"),
            Rect::new(348.0, 698.0, 51.0, 54.0),
        ));
        keys.push(button(
            "",
            Some("space"),
            Rect::new(103.0, 752.0, 187.0, 54.0),
        ));
        keys.push(button(
            "Emoji",
            Some("emoji"),
            Rect::new(54.0, 752.0, 49.0, 54.0),
        ));
        if let Some((name, enabled)) = action {
            let mut key = button(name, Some(name), Rect::new(330.0, 752.0, 69.0, 54.0));
            key.is_enabled = enabled;
            keys.push(key);
        }
        keys
    }

    // MARK: Parsing

    #[test]
    fn rotate_takes_a_fixed_orientation_or_a_quarter_turn() {
        for (word, expected) in [
            ("portrait", RotateTarget::To(DeviceOrientation::Portrait)),
            (
                "landscape_left",
                RotateTarget::To(DeviceOrientation::LandscapeLeft),
            ),
            (
                "landscape_right",
                RotateTarget::To(DeviceOrientation::LandscapeRight),
            ),
            (
                "portrait_upside_down",
                RotateTarget::To(DeviceOrientation::PortraitUpsideDown),
            ),
            ("left", RotateTarget::Left),
            ("right", RotateTarget::Right),
        ] {
            assert_eq!(
                parse("rotate", json!({"orientation": word})).unwrap(),
                NavigationCall::Rotate(expected, None),
                "{word}"
            );
        }
        // The neighbours' rule: the word is matched ignoring case.
        assert_eq!(
            parse("rotate", json!({"orientation": "Landscape_Left"})).unwrap(),
            NavigationCall::Rotate(RotateTarget::To(DeviceOrientation::LandscapeLeft), None)
        );
    }

    #[test]
    fn rotate_refuses_a_missing_or_unknown_orientation_with_the_choices() {
        assert_eq!(
            parse("rotate", json!({})).unwrap_err(),
            "rotate: \"orientation\" is required."
        );
        assert_eq!(
            parse("rotate", json!({"orientation": "sideways"})).unwrap_err(),
            "rotate: \"orientation\" must be one of \"portrait\", \"landscape_left\", \"landscape_right\", \"portrait_upside_down\", \"left\", \"right\"."
        );
    }

    #[test]
    fn go_back_and_hide_keyboard_take_only_a_device() {
        assert_eq!(
            parse("go_back", json!({"device": "Fake iPhone"})).unwrap(),
            NavigationCall::GoBack
        );
        assert_eq!(
            parse("hide_keyboard", json!({})).unwrap(),
            NavigationCall::HideKeyboard
        );
    }

    #[test]
    fn the_schemas_name_the_orientations() {
        let schema = Tool::Rotate.input_schema();
        assert_eq!(schema["required"], json!(["orientation"]));
        assert_eq!(
            schema["properties"]["orientation"]["enum"],
            json!(ROTATE_CHOICES)
        );
        for tool in [Tool::GoBack, Tool::HideKeyboard] {
            let schema = tool.input_schema();
            assert!(schema.get("required").is_none(), "{tool:?}");
            assert_eq!(schema["properties"]["device"]["type"], "string");
        }
    }

    #[test]
    fn summaries_say_what_is_asked() {
        let summary = |args: Value| parse("rotate", args).unwrap().summary();
        assert_eq!(
            summary(json!({"orientation": "landscape_left"})),
            "Rotate to landscape left"
        );
        assert_eq!(
            summary(json!({"orientation": "right"})),
            "Rotate a quarter turn right"
        );
        assert_eq!(NavigationCall::GoBack.summary(), "Go back");
        assert_eq!(NavigationCall::HideKeyboard.summary(), "Hide keyboard");
    }

    // MARK: The back button

    #[test]
    fn the_navigation_bars_back_button_is_found_by_its_identifier() {
        let tree = screen(vec![
            button(
                "General",
                Some("BackButton"),
                Rect::new(16.0, 62.0, 44.0, 44.0),
            ),
            button("Back", None, Rect::new(34.0, 792.0, 48.0, 48.0)),
        ]);
        let found = find_back_button(&tree).unwrap();
        assert_eq!(found.label.as_deref(), Some("General"));
    }

    #[test]
    fn a_button_named_back_counts_only_at_the_top() {
        let top = screen(vec![button("Back", None, Rect::new(8.0, 60.0, 60.0, 44.0))]);
        assert!(find_back_button(&top).is_some());
        // Safari's bottom toolbar goes back in the page, not in the navigation stack.
        let bottom = screen(vec![button(
            "Back",
            None,
            Rect::new(34.0, 792.0, 48.0, 48.0),
        )]);
        assert_eq!(find_back_button(&bottom), None);
    }

    #[test]
    fn a_disabled_or_missing_back_button_is_not_one() {
        let mut disabled = button("Back", Some("BackButton"), Rect::new(8.0, 60.0, 60.0, 44.0));
        disabled.is_enabled = false;
        assert_eq!(find_back_button(&screen(vec![disabled])), None);
        assert_eq!(find_back_button(&screen(vec![])), None);
    }

    // MARK: The keyboard

    #[test]
    fn keyboard_bounds_must_belong_to_the_upright_display() {
        let screen = Size::new(200.0, 400.0);
        let area = Rect::new(0.0, 250.0, 200.0, 150.0);
        let key = Rect::new(160.0, 345.0, 40.0, 42.0);
        let report = |size, keyboard, action| {
            keyboard_report(DeviceOrientation::Portrait, size, keyboard, action)
        };
        assert!(report(screen, Some(area), Some(key)).is_ok());
        assert!(report(screen, None, Some(key)).is_err());
        assert!(report(screen, Some(area), Some(area)).is_err());
        assert!(report(screen, Some(key), Some(area)).is_err());
        assert!(report(screen, Some(Rect::new(0.0, 0.0, 200.0, 400.0)), None).is_err());
        assert!(report(screen, Some(Rect::new(0.0, 200.0, 201.0, 200.0)), None).is_err());
        assert!(report(Size::new(f64::NAN, 400.0), None, None).is_err());
        assert!(report(Size::new(0.0, 400.0), None, None).is_err());
    }

    #[test]
    fn ime_action_needs_a_single_enabled_action_on_the_keyboard() {
        let app_button = button("Done", None, Rect::new(10.0, 70.0, 100.0, 44.0));
        assert!(action_key(&screen(vec![app_button.clone()])).is_none());
        for name in ["Search", "Next", "Go", "Done", "Send"] {
            let mut keys = keyboard(Some((name, true)));
            keys.push(app_button.clone());
            let tree = screen(keys);
            let key = action_key(&tree).unwrap();
            assert_eq!(key.label.as_deref(), Some(name));
            assert!(key.frame.y > 700.0);
        }
        for action in [
            None,
            Some(("Next", false)),
            Some(("Return", true)),
            Some(("Enter", true)),
        ] {
            assert!(action_key(&screen(keyboard(action))).is_none());
        }
        let mut keys = keyboard(None);
        keys.push(button("Send", None, Rect::new(60.0, 567.0, 60.0, 40.0)));
        assert!(action_key(&screen(keys)).is_none());
        let mut keys = keyboard(Some(("Go", true)));
        keys.push(button("Done", None, Rect::new(100.0, 752.0, 60.0, 54.0)));
        assert!(action_key(&screen(keys)).is_none());
    }

    #[test]
    fn a_keyboard_is_recognised_by_its_keys() {
        let tree = screen(keyboard(None));
        assert!(inspect_keyboard(&tree).showing);
        let without = screen(vec![
            button(
                "Sign In",
                Some("sign-in"),
                Rect::new(24.0, 270.0, 354.0, 50.0),
            ),
            button("delete", Some("delete"), Rect::new(24.0, 700.0, 60.0, 40.0)),
        ]);
        // One button called delete is a button of the app.
        assert!(!inspect_keyboard(&without).showing);
    }

    #[test]
    fn a_number_pad_is_a_keyboard_too() {
        let mut keys: Vec<UiElement> = "1234567890"
            .chars()
            .enumerate()
            .map(|(i, c)| {
                button(
                    &c.to_string(),
                    None,
                    Rect::new(
                        10.0 + 90.0 * (i % 3) as f64,
                        600.0 + 50.0 * (i / 3) as f64,
                        90.0,
                        50.0,
                    ),
                )
            })
            .collect();
        keys.push(button(
            "delete",
            Some("delete"),
            Rect::new(280.0, 750.0, 90.0, 50.0),
        ));
        assert!(inspect_keyboard(&screen(keys)).showing);
    }

    #[test]
    fn the_keys_that_only_close_the_keyboard_are_found_in_order_of_preference() {
        let mut keys = keyboard(Some(("return", true)));
        keys.push(button(
            "Done",
            Some("Done"),
            Rect::new(330.0, 545.0, 60.0, 40.0),
        ));
        let tree = screen(keys);
        let view = inspect_keyboard(&tree);
        assert_eq!(view.closing_key.map(|(_, name)| name), Some("Done"));
        // An iPad's keyboard has a key of its own.
        let mut keys = keyboard(Some(("return", true)));
        keys.push(button(
            "Hide keyboard",
            None,
            Rect::new(340.0, 800.0, 50.0, 50.0),
        ));
        let tree = screen(keys);
        assert_eq!(
            inspect_keyboard(&tree).closing_key.map(|(_, name)| name),
            Some("Hide keyboard")
        );
        let tree = screen(keyboard(Some(("return", true))));
        assert_eq!(
            inspect_keyboard(&tree).closing_key.map(|(_, name)| name),
            Some("return")
        );
    }

    #[test]
    fn a_keyboard_whose_action_would_submit_has_no_closing_key() {
        for action in ["Go", "Search", "Send", "Next"] {
            let tree = screen(keyboard(Some((action, true))));
            let view = inspect_keyboard(&tree);
            assert!(view.showing);
            assert_eq!(view.closing_key, None, "{action}");
            assert_eq!(view.submitting_key, Some(action.to_lowercase()));
        }
        // A switched-off Go key still says what the keyboard's action is.
        let tree = screen(keyboard(Some(("Go", false))));
        assert_eq!(
            inspect_keyboard(&tree).submitting_key.as_deref(),
            Some("go")
        );
    }

    #[test]
    fn a_done_button_in_the_navigation_bar_does_not_close_the_keyboard() {
        let mut keys = keyboard(None);
        keys.push(button(
            "Done",
            Some("Done"),
            Rect::new(330.0, 60.0, 60.0, 44.0),
        ));
        let tree = screen(keys);
        assert_eq!(inspect_keyboard(&tree).closing_key, None);
    }

    /// The Create Account form as the simulator reads it with the keyboard up: iOS leaves out
    /// the button the keyboard hides, while the switch row is half under the keyboard.
    fn form_with_keyboard() -> UiElement {
        let mut children = vec![
            UiElement::new("Heading", Rect::new(16.0, 120.0, 247.0, 42.7)).label("Create Account"),
            UiElement::new("TextField", Rect::new(32.0, 388.0, 338.0, 23.0))
                .label("Confirm password"),
            UiElement::new("CheckBox", Rect::new(16.0, 547.3, 370.0, 54.0))
                .label("I agree to the terms")
                .value("0")
                .traits(&["switch"]),
            UiElement::new("GenericElement", Rect::new(0.0, 590.0, 402.0, 284.0)),
        ];
        children.extend(keyboard(Some(("Return", true))));
        screen(children)
    }

    fn label(text: &str) -> ElementQuery {
        ElementQuery::Label(text.into())
    }

    #[test]
    fn the_keyboard_begins_above_the_frame_of_its_keys() {
        assert_eq!(keyboard_top(&form_with_keyboard()), Some(570.0));
        // Without the element that holds the keys, the top row of keys places it.
        assert_eq!(keyboard_top(&screen(keyboard(None))), Some(560.0));
        assert_eq!(keyboard_top(&screen(vec![])), None);
    }

    #[test]
    fn what_the_keyboard_covers_is_refused_with_advice() {
        use super::super::exec::resolve_clear_of_keyboard as resolve;
        let tree = form_with_keyboard();
        // Only the title matches: the button with the same label is under the keyboard.
        let title = resolve(&label("Create Account"), &tree).unwrap_err();
        assert!(
            title.starts_with("Only Heading \"Create Account\""),
            "{title}"
        );
        assert!(title.contains("hide_keyboard"), "{title}");
        // The switch would be touched at its trailing end, which is on the keyboard.
        let row = resolve(&label("I agree to the terms"), &tree).unwrap_err();
        assert!(row.contains("partly under the keyboard"), "{row}");
        assert!(row.contains("hide_keyboard"), "{row}");
        // Nothing matches at all.
        let missing = resolve(&label("Sign In"), &tree).unwrap_err();
        assert!(missing.contains("may be under it"), "{missing}");
        // What is clear of the keyboard, and the keyboard's own keys, are found as usual.
        assert_eq!(
            resolve(&label("Confirm password"), &tree).unwrap().role,
            "TextField"
        );
        assert_eq!(resolve(&label("q"), &tree).unwrap().role, "Button");
        assert_eq!(
            resolve(&ElementQuery::Identifier("Return".into()), &tree)
                .unwrap()
                .role,
            "Button"
        );
        // Without a keyboard, the title is the one match and nothing is refused.
        let without = screen(vec![
            UiElement::new("Heading", Rect::new(16.0, 120.0, 247.0, 42.7)).label("Create Account"),
        ]);
        assert_eq!(
            resolve(&label("Create Account"), &without).unwrap().role,
            "Heading"
        );
    }
}
