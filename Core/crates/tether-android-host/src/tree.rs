//! The screen's elements from the hierarchy XML that `uiautomator dump` and the on-device reader
//! write, as the core's `UiElement` tree. Follows `AndroidAccessibility` in `Packages/TetherAndroid`.
//!
//! Bounds come in pixels of the screen as it is shown (turned); the core wants points in the
//! native orientation, so each frame is turned back and divided by the scale.

use std::collections::HashMap;

use quick_xml::{Reader, XmlVersion, events::Event};
use tether_core::model::{DeviceError, Point, Rect, Size, UiElement};
use tether_core::orientation::DeviceOrientation;

use crate::parse;

/// The deepest hierarchy read; Android's own views stay far below it.
const MAX_DEPTH: usize = 256;
/// The most nodes read from one hierarchy.
const MAX_NODES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    /// Framebuffer size in the native (portrait) orientation, in pixels.
    pub native_pixels: Size,
    pub scale: f64,
    pub orientation: DeviceOrientation,
}

impl Geometry {
    /// A rectangle in shown pixels as native points.
    fn native_points(&self, rect: Rect) -> Rect {
        let a = self
            .orientation
            .native_point(Point::new(rect.x, rect.y), self.native_pixels);
        let b = self.orientation.native_point(
            Point::new(rect.x + rect.width, rect.y + rect.height),
            self.native_pixels,
        );
        Rect::new(
            a.x.min(b.x) / self.scale,
            a.y.min(b.y) / self.scale,
            (a.x - b.x).abs() / self.scale,
            (a.y - b.y).abs() / self.scale,
        )
    }
}

/// The XML in a dump's output, which may carry a trailing "UI hierchary dumped to: …" line.
pub fn xml_in_output(text: &str) -> Option<&str> {
    let start = text.find("<?xml").or_else(|| text.find("<hierarchy"))?;
    let end = text.rfind("</hierarchy>")? + "</hierarchy>".len();
    (start < end).then(|| &text[start..end])
}

/// "[0,63][1080,210]" as a rectangle.
pub fn bounds(text: &str) -> Option<Rect> {
    let numbers: Vec<f64> = text
        .split(['[', ']', ','])
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<f64>())
        .collect::<Result<_, _>>()
        .ok()?;
    let [x1, y1, x2, y2] = numbers[..] else {
        return None;
    };
    Some(Rect::new(x1, y1, (x2 - x1).max(0.0), (y2 - y1).max(0.0)))
}

/// The core's role (macOS accessibility names without "AX") for an Android view class.
pub fn role(class: &str, attributes: &HashMap<String, String>) -> &'static str {
    let name = class.rsplit('.').next().unwrap_or(class);
    let is = |key: &str| attributes.get(key).map(String::as_str) == Some("true");
    match name {
        "Button"
        | "ImageButton"
        | "MaterialButton"
        | "FloatingActionButton"
        | "AppCompatButton"
        | "AppCompatImageButton" => "Button",
        "TextView" | "AppCompatTextView" | "MaterialTextView" | "CheckedTextView" => {
            if is("clickable") {
                "Button"
            } else {
                "StaticText"
            }
        }
        "EditText"
        | "AppCompatEditText"
        | "TextInputEditText"
        | "AutoCompleteTextView"
        | "SearchAutoComplete" => {
            if is("password") {
                "SecureTextField"
            } else {
                "TextField"
            }
        }
        "ImageView" | "AppCompatImageView" => {
            if is("clickable") {
                "Button"
            } else {
                "Image"
            }
        }
        "CheckBox" | "AppCompatCheckBox" | "MaterialCheckBox" => "CheckBox",
        "Switch" | "SwitchCompat" | "SwitchMaterial" | "ToggleButton" => "Switch",
        "RadioButton" | "AppCompatRadioButton" => "RadioButton",
        "SeekBar" | "AppCompatSeekBar" | "Slider" => "Slider",
        "ProgressBar" => "ProgressIndicator",
        "ScrollView"
        | "HorizontalScrollView"
        | "NestedScrollView"
        | "RecyclerView"
        | "ListView"
        | "GridView"
        | "ViewPager" => "ScrollArea",
        "WebView" => "WebArea",
        "Spinner" => "PopUpButton",
        "TabWidget" | "TabLayout" => "TabGroup",
        _ if is("clickable") => "Button",
        _ if is("scrollable") => "ScrollArea",
        _ => "Group",
    }
}

fn element(attributes: &HashMap<String, String>, geometry: &Geometry) -> UiElement {
    let get = |key: &str| attributes.get(key).map(String::as_str);
    let non_empty = |key: &str| {
        get(key)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let role = role(get("class").unwrap_or(""), attributes);
    let text = if get("password") == Some("true") {
        None
    } else {
        non_empty("text")
    };
    let description = non_empty("content-desc");
    let is_field = role == "TextField" || role == "SecureTextField";
    let is_toggle = get("checkable") == Some("true");
    let mut label = description
        .clone()
        .or_else(|| if is_field { None } else { text.clone() });
    let mut value = None;
    if is_field {
        value = text.clone();
        // An empty field shows its hint as its text; keep it as the label so agents find it.
        if label.is_none() {
            label = non_empty("hint");
        }
    } else if role == "Slider" {
        value = get("state-description")
            .or_else(|| get("stateDescription"))
            .map(str::to_owned)
            .or_else(|| text.clone());
        if value == text {
            label = description.clone();
        }
    } else if is_toggle && let Some(checked @ ("true" | "false")) = get("checked") {
        value = Some(if checked == "true" { "1" } else { "0" }.into());
    }
    let mut traits = Vec::new();
    for (attribute, name) in [
        ("selected", "selected"),
        ("focused", "focused"),
        ("scrollable", "scrollable"),
        ("long-clickable", "longClickable"),
        ("password", "secure"),
    ] {
        if get(attribute) == Some("true") {
            traits.push(name.to_owned());
        }
    }
    if is_field && get("focused") == Some("true") && get("password") == Some("false") {
        traits.push("nonSecure".into());
    }
    if is_toggle && !is_field {
        traits.push("checkable".into());
        if get("checked") == Some("true") {
            traits.push("checked".into());
        }
    }
    let frame = get("bounds")
        .and_then(bounds)
        .map(|rect| geometry.native_points(rect))
        .unwrap_or_default();
    let hint = non_empty("hint").filter(|hint| Some(hint) != label.as_ref());
    UiElement {
        role: role.into(),
        label,
        value,
        identifier: non_empty("resource-id"),
        hint,
        frame,
        is_enabled: get("enabled") != Some("false"),
        traits,
        children: Vec::new(),
    }
}

/// A node as read, with what tells whether a view drawn in front hides it.
struct ReadNode {
    element: UiElement,
    drawing_order: Option<i64>,
    takes_touches: bool,
    children: Vec<ReadNode>,
}

/// The drawing orders of one parent's children, with the ones Android left out (0) filled in
/// where they follow from the rest. See `AndroidAccessibility.drawingOrders`.
pub fn drawing_orders(reported: &[Option<i64>]) -> Vec<Option<i64>> {
    let known: Vec<i64> = reported
        .iter()
        .flatten()
        .copied()
        .filter(|o| *o > 0)
        .collect();
    if known.is_empty() || !reported.contains(&Some(0)) {
        return reported.to_vec();
    }
    let mut unique = known.clone();
    unique.sort_unstable();
    unique.dedup();
    let fills_back =
        known.iter().max() == Some(&(known.len() as i64)) && unique.len() == known.len();
    let front = fills_back.then_some(known.len() as i64 + 1);
    reported
        .iter()
        .map(|order| if *order == Some(0) { front } else { *order })
        .collect()
}

fn is_empty(rect: &Rect) -> bool {
    rect.width <= 0.0 || rect.height <= 0.0
}

fn contains(outer: &Rect, inner: &Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

/// The tree without the nodes a view drawn in front of them covers completely.
fn uncovered(node: ReadNode, covers: &[Rect]) -> UiElement {
    let mut element = node.element;
    let orders = drawing_orders(
        &node
            .children
            .iter()
            .map(|child| child.drawing_order)
            .collect::<Vec<_>>(),
    );
    let fronts: Vec<(Option<i64>, bool, Rect)> = node
        .children
        .iter()
        .zip(&orders)
        .map(|(child, order)| (*order, child.takes_touches, child.element.frame))
        .collect();
    for (index, child) in node.children.into_iter().enumerate() {
        let mut inherited = covers.to_vec();
        if let Some(order) = orders[index] {
            for (other, takes, frame) in &fronts {
                if *takes && !is_empty(frame) && other.is_some_and(|other| other > order) {
                    inherited.push(*frame);
                }
            }
        }
        let frame = child.element.frame;
        if !is_empty(&frame) && inherited.iter().any(|cover| contains(cover, &frame)) {
            continue;
        }
        element.children.push(uncovered(child, &inherited));
    }
    element
}

/// Parses a hierarchy. The root is an "Application" element covering the whole display, with
/// one child per window. The hierarchy's own `rotation` attribute overrides the orientation.
pub fn tree(xml: &str, geometry: Geometry) -> Result<UiElement, DeviceError> {
    let failed = |reason: &str| {
        DeviceError::OperationFailed(format!("Could not read the accessibility tree: {reason}."))
    };
    let mut geometry = geometry;
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack: Vec<ReadNode> = Vec::new();
    let mut root = None;
    let mut nodes = 0usize;
    loop {
        let event = reader
            .read_event()
            .map_err(|error| failed(&error.to_string()))?;
        match event {
            Event::Start(tag) => {
                let name = tag.local_name();
                let name = name.as_ref();
                if name != "hierarchy" && name != "node" {
                    continue;
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(failed("the hierarchy is too deep"));
                }
                nodes += 1;
                if nodes > MAX_NODES {
                    return Err(failed("the hierarchy has too many elements"));
                }
                let mut attributes = HashMap::new();
                for attribute in tag.attributes() {
                    let attribute = attribute.map_err(|error| failed(&error.to_string()))?;
                    let value = attribute
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|error| failed(&error.to_string()))?;
                    attributes.insert(attribute.key.as_ref().to_owned(), value.into_owned());
                }
                if name == "hierarchy" {
                    if let Some(rotation) = attributes.get("rotation").and_then(|r| r.parse().ok())
                    {
                        geometry.orientation = parse::orientation(rotation);
                    }
                    let size = geometry.native_pixels;
                    stack.push(ReadNode {
                        element: UiElement::new(
                            "Application",
                            Rect::new(
                                0.0,
                                0.0,
                                size.width / geometry.scale,
                                size.height / geometry.scale,
                            ),
                        ),
                        drawing_order: None,
                        takes_touches: false,
                        children: Vec::new(),
                    });
                    continue;
                }
                // The root names the app only when it holds a single window.
                if stack.len() == 1 {
                    stack[0].element.identifier = if stack[0].children.is_empty() {
                        attributes.get("package").cloned()
                    } else {
                        None
                    };
                }
                let element = element(&attributes, &geometry);
                let takes_touches = attributes.get("clickable").map(String::as_str) == Some("true")
                    || attributes.get("scrollable").map(String::as_str) == Some("true")
                    || ["Slider", "TextField", "SecureTextField", "WebArea"]
                        .contains(&element.role.as_str());
                stack.push(ReadNode {
                    element,
                    drawing_order: attributes.get("drawing-order").and_then(|o| o.parse().ok()),
                    takes_touches,
                    children: Vec::new(),
                });
            }
            Event::End(tag) => {
                let name = tag.local_name();
                if name.as_ref() != "hierarchy" && name.as_ref() != "node" {
                    continue;
                }
                let Some(node) = stack.pop() else {
                    continue;
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(uncovered(node, &[])),
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    root.ok_or_else(|| failed("no hierarchy"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../Packages/TetherAndroid/Tests/TetherAndroidTests/Fixtures/"
        );
        std::fs::read_to_string(format!("{path}{name}")).unwrap()
    }

    fn phone() -> Geometry {
        Geometry {
            native_pixels: Size::new(1080.0, 2340.0),
            scale: 2.75,
            orientation: DeviceOrientation::Portrait,
        }
    }

    #[test]
    fn reads_the_settings_screen() {
        let root = tree(&fixture("uiautomator-settings.xml"), phone()).unwrap();
        assert_eq!(root.role, "Application");
        assert_eq!(root.identifier.as_deref(), Some("com.android.settings"));
        assert!((root.frame.width - 1080.0 / 2.75).abs() < 0.01);
        let all = root.flattened();
        assert!(all.len() > 10);
        assert!(all.iter().any(|e| e.label.is_some()));
        for element in &all {
            assert!(element.frame.x >= -0.01 && element.frame.x + element.frame.width <= 393.0);
        }
    }

    #[test]
    fn turns_landscape_bounds_back_to_native_points() {
        let root = tree(&fixture("uiautomator-settings-landscape.xml"), phone()).unwrap();
        // Every frame lies inside the portrait screen, in points.
        for element in root.flattened() {
            assert!(element.frame.x + element.frame.width <= 1080.0 / 2.75 + 0.5);
            assert!(element.frame.y + element.frame.height <= 2340.0 / 2.75 + 0.5);
        }
    }

    #[test]
    fn maps_fields_toggles_and_hints() {
        let xml = r#"<hierarchy rotation="0">
          <node class="android.widget.FrameLayout" package="com.example" bounds="[0,0][1080,2340]">
            <node class="android.widget.EditText" text="" hint="Email" focused="true" password="false" resource-id="com.example:id/email" bounds="[0,0][1080,110]"/>
            <node class="android.widget.EditText" text="secret" password="true" bounds="[0,110][1080,220]"/>
            <node class="android.widget.Switch" checkable="true" checked="true" text="Wi-Fi" bounds="[0,220][1080,330]"/>
            <node class="android.widget.TextView" text="Plain" enabled="false" bounds="[0,330][1080,440]"/>
          </node>
        </hierarchy>"#;
        let root = tree(xml, phone()).unwrap();
        let window = &root.children[0];
        let email = &window.children[0];
        assert_eq!(email.role, "TextField");
        assert_eq!(email.label.as_deref(), Some("Email"));
        assert_eq!(email.hint, None);
        assert!(email.traits.contains(&"focused".to_owned()));
        assert!(email.traits.contains(&"nonSecure".to_owned()));
        assert_eq!(email.identifier.as_deref(), Some("com.example:id/email"));
        let password = &window.children[1];
        assert_eq!(password.role, "SecureTextField");
        assert_eq!(password.value, None);
        let switch = &window.children[2];
        assert_eq!(switch.value.as_deref(), Some("1"));
        assert!(switch.traits.contains(&"checked".to_owned()));
        assert!(!window.children[3].is_enabled);
        assert_eq!(window.children[3].role, "StaticText");
    }

    #[test]
    fn leaves_out_what_a_view_in_front_covers() {
        let xml = r#"<hierarchy rotation="0">
          <node class="android.widget.FrameLayout" package="com.example" bounds="[0,0][1080,2340]">
            <node class="android.widget.Button" text="Behind" clickable="true" drawing-order="1" bounds="[100,100][300,200]"/>
            <node class="android.webkit.WebView" drawing-order="2" bounds="[0,0][1080,2340]"/>
          </node>
        </hierarchy>"#;
        let root = tree(xml, phone()).unwrap();
        let window = &root.children[0];
        assert_eq!(window.children.len(), 1);
        assert_eq!(window.children[0].role, "WebArea");
    }

    #[test]
    fn fills_in_unknown_drawing_orders() {
        assert_eq!(
            drawing_orders(&[Some(1), Some(0), Some(2)]),
            vec![Some(1), Some(3), Some(2)]
        );
        assert_eq!(drawing_orders(&[Some(2), Some(0)]), vec![Some(2), None]);
        assert_eq!(drawing_orders(&[None, None]), vec![None, None]);
    }

    #[test]
    fn finds_the_xml_in_dump_output() {
        let output = "noise<?xml version='1.0'?><hierarchy rotation=\"1\"></hierarchy>\nUI hierchary dumped to: x";
        assert_eq!(
            xml_in_output(output),
            Some("<?xml version='1.0'?><hierarchy rotation=\"1\"></hierarchy>")
        );
        assert_eq!(
            xml_in_output("ERROR: null root node returned by UiTestAutomationBridge."),
            None
        );
        assert_eq!(
            bounds("[0,63][1080,210]"),
            Some(Rect::new(0.0, 63.0, 1080.0, 147.0))
        );
        assert_eq!(bounds("[0,63]"), None);
    }

    #[test]
    fn refuses_a_broken_document() {
        assert!(tree("<hierarchy><node></hierarchy>", phone()).is_err());
        assert!(tree("", phone()).is_err());
    }
}
