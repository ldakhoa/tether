//! What VoiceOver would do with a screen: which elements it stops on, in which order, and what
//! it says for each. Worked out from the accessibility tree alone; the simulator cannot run
//! VoiceOver itself.
//!
//! **Stops.** A control (button, link, switch, field, cell, …) is one stop, and whatever is
//! inside it is part of it, as VoiceOver reads a control's content as its label. Text, images
//! and other leaves are stops. Containers (groups, lists, the window) are not, unless one has
//! something to say and no stop inside it, which is how an element that combines its children
//! appears. Elements without a size, and elements wholly off the screen, are left out: the
//! navigator reads the screen as it is now and does not scroll.
//!
//! **Order.** Not the tree's order: the simulator returns each container's children in the
//! app's order but appends what it found by hit-testing (the status bar, floating buttons) at
//! the end. VoiceOver's default for UIKit is to read top to bottom and, within a line, leading
//! to trailing; the navigator does the same, grouping stops into lines by vertical overlap. An
//! app that sets its own order (`accessibilityElements`, SwiftUI's sort priority) may be read
//! differently by the real VoiceOver. Right-to-left layouts are read left to right here.
//!
//! **Announcement.** "Selected" first when selected, then the label, the value, the kind of
//! element ("Button", "Heading", …) and "Dimmed" when it is disabled; the hint follows after a
//! pause.

use serde_json::json;

use super::roles::{self, Kind};
use crate::model::{Point, Rect, UiElement};
use crate::ui::{fold, format};

/// At most this many stops are written; the rest are counted.
const MAX_STOPS: usize = 500;
/// At most this many characters of a label, value, hint or announcement are written.
const MAX_STOP_TEXT: usize = 500;

/// One element VoiceOver stops on.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop<'a> {
    pub element: &'a UiElement,
    pub announcement: Announcement,
    pub is_heading: bool,
}

impl Stop<'_> {
    /// Where VoiceOver's double tap lands: the element's centre.
    pub fn activation_point(&self) -> Point {
        self.element.frame.center()
    }
}

/// What VoiceOver says for an element, in parts and as one sentence.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Announcement {
    pub label: Option<String>,
    pub value: Option<String>,
    /// Spoken after the value, e.g. "Button", "Heading", "Selected", "Dimmed".
    pub traits: Vec<String>,
    pub hint: Option<String>,
    /// Everything VoiceOver says, in order: "Selected, Wi-Fi, On, Switch button. Double tap to
    /// toggle."
    pub text: String,
}

/// The elements VoiceOver would stop on, in reading order. `root` is the whole screen.
pub fn stops(root: &UiElement) -> Vec<Stop<'_>> {
    let screen = root.frame;
    let mut found: Vec<&UiElement> = Vec::new();
    for child in &root.children {
        collect(child, screen, &mut found);
    }
    let found = without_repeats(found);
    reading_order(found)
        .into_iter()
        .map(|element| Stop {
            element,
            announcement: announce(element),
            is_heading: roles::is_heading(element),
        })
        .collect()
}

/// The reading order as text, one numbered line per stop with the point to tap. `reader` is the
/// screen reader's name, "VoiceOver" or "TalkBack".
pub fn describe(root: &UiElement, reader: &str) -> String {
    let found = stops(root);
    if found.is_empty() {
        return format!("Nothing on screen for {reader} to read.");
    }
    let mut lines = vec![format!(
        "{reader}'s reading order, {} element{}, worked out from the accessibility tree (an app that sets its own order may be read differently). The point after each is where {reader}'s double tap lands.",
        found.len(),
        if found.len() == 1 { "" } else { "s" }
    )];
    for (index, stop) in found.iter().take(MAX_STOPS).enumerate() {
        let point = stop.activation_point();
        lines.push(format!(
            "{}. {} · tap {}, {}",
            index + 1,
            cut(&stop.announcement.text).replace('\n', " "),
            format::number(point.x),
            format::number(point.y)
        ));
    }
    if found.len() > MAX_STOPS {
        lines.push(format!("[{} more not shown.]", found.len() - MAX_STOPS));
    }
    lines.join("\n")
}

/// The reading order as JSON: `screen` (`width`, `height`), `reader`, `stops` and `omitted`.
/// Each stop has `announcement` (everything said), `label`, `value`, `traits`, `hint`,
/// `heading`, `frame` and `activation_point`, in display points.
pub fn describe_json(root: &UiElement, reader: &str) -> String {
    let found = stops(root);
    let written: Vec<serde_json::Value> = found
        .iter()
        .take(MAX_STOPS)
        .map(|stop| {
            let said = &stop.announcement;
            let frame = stop.element.frame;
            let point = stop.activation_point();
            let mut object = json!({
                "announcement": cut(&said.text),
                "traits": said.traits,
                "heading": stop.is_heading,
                "frame": { "x": frame.x, "y": frame.y, "width": frame.width, "height": frame.height },
                "activation_point": { "x": point.x, "y": point.y },
            });
            for (key, text) in [("label", &said.label), ("value", &said.value), ("hint", &said.hint)] {
                if let Some(text) = text {
                    object[key] = json!(cut(text));
                }
            }
            object
        })
        .collect();
    json!({
        "screen": { "width": root.frame.width, "height": root.frame.height },
        "reader": reader,
        "omitted": found.len() - written.len(),
        "stops": written,
    })
    .to_string()
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_STOP_TEXT).collect()
}

/// Whether VoiceOver would stop on `element` itself (rather than on its children or not at all).
fn collect<'a>(element: &'a UiElement, screen: Rect, found: &mut Vec<&'a UiElement>) {
    let visible = has_area(element.frame) && intersects(element.frame, screen);
    match roles::kind(element) {
        Kind::Control | Kind::TextInput => {
            if visible {
                found.push(element);
            }
        }
        Kind::Container => {
            let before = found.len();
            for child in &element.children {
                collect(child, screen, found);
            }
            if found.len() == before && visible && roles::says_something(element) {
                found.push(element);
            }
        }
        Kind::Text | Kind::Image | Kind::Other => {
            if visible {
                found.push(element);
            } else {
                for child in &element.children {
                    collect(child, screen, found);
                }
            }
        }
    }
}

/// Drops an element when another one with the same label holds it: a switch reported both as
/// its row and as the control inside it is one stop.
fn without_repeats(found: Vec<&UiElement>) -> Vec<&UiElement> {
    let mut kept: Vec<&UiElement> = Vec::new();
    for (i, element) in found.iter().enumerate() {
        let label = element.label.as_deref().map(fold);
        let repeated = found.iter().enumerate().any(|(j, other)| {
            j != i
                && label.is_some()
                && other.label.as_deref().map(fold) == label
                && contains(other.frame, element.frame)
                && (other.frame != element.frame || j < i)
        });
        if !repeated {
            kept.push(element);
        }
    }
    kept
}

/// Top to bottom in lines, leading to trailing within a line. An element joins the current line
/// when its vertical centre lies within the line's first element.
fn reading_order(mut elements: Vec<&UiElement>) -> Vec<&UiElement> {
    elements.sort_by(|a, b| top(a).total_cmp(&top(b)).then(left(a).total_cmp(&left(b))));
    let mut lines: Vec<Vec<&UiElement>> = Vec::new();
    for element in elements {
        let centre = top(element) + element.frame.height.abs() / 2.0;
        match lines.last_mut() {
            Some(line) if centre < top(line[0]) + line[0].frame.height.abs() => line.push(element),
            _ => lines.push(vec![element]),
        }
    }
    lines
        .into_iter()
        .flat_map(|mut line| {
            line.sort_by(|a, b| left(a).total_cmp(&left(b)).then(top(a).total_cmp(&top(b))));
            line
        })
        .collect()
}

fn top(element: &UiElement) -> f64 {
    element.frame.y.min(element.frame.y + element.frame.height)
}

fn left(element: &UiElement) -> f64 {
    element.frame.x.min(element.frame.x + element.frame.width)
}

/// What VoiceOver says for `element`.
pub fn announce(element: &UiElement) -> Announcement {
    let label = roles::label(element);
    let kind = roles::kind(element);
    let spoken_value = roles::value(element).map(|value| {
        if roles::is_switch(element) {
            match value {
                "0" => "Off".to_owned(),
                "1" => "On".to_owned(),
                other => other.to_owned(),
            }
        } else {
            value.to_owned()
        }
    });
    // A field's placeholder shows as its value; VoiceOver reads it once.
    let value = spoken_value.filter(|v| label.as_deref().map(fold) != Some(fold(v)));
    let mut traits: Vec<String> = Vec::new();
    if let Some(name) = roles::spoken_kind(element) {
        traits.push(name.to_owned());
    }
    if roles::is_heading(element) && !traits.iter().any(|t| t == "Heading") {
        traits.push("Heading".into());
    }
    if !element.is_enabled {
        traits.push("Dimmed".into());
    }
    let selected = roles::has_trait(element, "selected");
    let hint = element
        .hint
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_owned)
        .or_else(|| default_hint(element, kind).map(str::to_owned));

    let mut parts: Vec<String> = Vec::new();
    if selected {
        parts.push("Selected".into());
    }
    parts.extend(label.clone());
    parts.extend(value.clone());
    parts.extend(traits.iter().cloned());
    let mut text = parts.join(", ");
    if text.is_empty() {
        // VoiceOver lands on the element and says nothing useful.
        text = "(nothing to read)".into();
    }
    if let Some(hint) = &hint {
        text = format!("{text}. {hint}");
    }
    if selected {
        traits.insert(0, "Selected".into());
    }
    Announcement {
        label,
        value,
        traits,
        hint,
        text,
    }
}

/// The hint VoiceOver adds for some kinds of element when the app gives none.
fn default_hint(element: &UiElement, kind: Kind) -> Option<&'static str> {
    if !element.is_enabled {
        return None;
    }
    if roles::is_switch(element) {
        return Some("Double tap to toggle.");
    }
    if kind == Kind::TextInput {
        return Some("Double tap to edit.");
    }
    if roles::is_adjustable(element) {
        return Some("Swipe up or down with one finger to adjust the value.");
    }
    None
}

pub(crate) fn has_area(frame: Rect) -> bool {
    frame.width.abs() > 0.0 && frame.height.abs() > 0.0
}

/// Whether two rectangles share some area.
pub(crate) fn intersects(a: Rect, b: Rect) -> bool {
    overlap(a, b) > 0.0
}

/// The area two rectangles share.
pub(crate) fn overlap(a: Rect, b: Rect) -> f64 {
    let (a, b) = (normalized(a), normalized(b));
    let width = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let height = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    if width <= 0.0 || height <= 0.0 {
        0.0
    } else {
        width * height
    }
}

/// Whether `outer` holds all of `inner`, allowing half a point for rounding.
pub(crate) fn contains(outer: Rect, inner: Rect) -> bool {
    let (o, i) = (normalized(outer), normalized(inner));
    i.x >= o.x - 0.5
        && i.y >= o.y - 0.5
        && i.x + i.width <= o.x + o.width + 0.5
        && i.y + i.height <= o.y + o.height + 0.5
}

pub(crate) fn normalized(r: Rect) -> Rect {
    let (x, width) = if r.width < 0.0 {
        (r.x + r.width, -r.width)
    } else {
        (r.x, r.width)
    };
    let (y, height) = if r.height < 0.0 {
        (r.y + r.height, -r.height)
    } else {
        (r.y, r.height)
    };
    Rect::new(x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(children: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .label("Settings")
            .children(children)
    }

    fn labels(root: &UiElement) -> Vec<String> {
        stops(root)
            .iter()
            .map(|s| s.element.label.clone().unwrap_or_default())
            .collect()
    }

    /// Settings' main screen as the simulator reports it: the status bar comes last because the
    /// simulator found it by hit-testing.
    fn settings() -> UiElement {
        screen(vec![
            UiElement::new("Heading", Rect::new(16.0, 120.0, 133.0, 43.0)).label("Settings"),
            UiElement::new("Group", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
                UiElement::new("Button", Rect::new(16.0, 388.0, 370.0, 54.0))
                    .label("General")
                    .identifier("com.apple.settings.general"),
                UiElement::new("Button", Rect::new(16.0, 442.0, 370.0, 54.0))
                    .label("Accessibility"),
                UiElement::new("GenericElement", Rect::new(138.0, 14.0, 125.0, 37.0))
                    .label("Dynamic Island, Empty"),
                UiElement::new("StaticText", Rect::new(57.0, 22.0, 35.0, 20.0)).label("4:12 AM"),
                UiElement::new("GenericElement", Rect::new(339.0, 26.0, 27.0, 13.0))
                    .label("100% battery power")
                    .value("Not charging"),
            ]),
            UiElement::new("TextField", Rect::new(33.0, 803.0, 336.0, 38.0))
                .value("Search")
                .traits(&["searchField"]),
            UiElement::new("Button", Rect::new(336.0, 811.0, 17.0, 22.0)).label("Dictate"),
            UiElement::new("Button", Rect::new(16.0, 1200.0, 370.0, 54.0)).label("Below"),
        ])
    }

    #[test]
    fn reads_top_to_bottom_then_leading_to_trailing() {
        assert_eq!(
            labels(&settings()),
            [
                "4:12 AM",
                "Dynamic Island, Empty",
                "100% battery power",
                "Settings",
                "General",
                "Accessibility",
                "",
                "Dictate"
            ]
        );
    }

    #[test]
    fn a_tall_element_and_the_lines_beside_it_form_one_line() {
        let root = screen(vec![
            UiElement::new("StaticText", Rect::new(80.0, 130.0, 200.0, 20.0)).label("Subtitle"),
            UiElement::new("Image", Rect::new(16.0, 100.0, 56.0, 56.0)).label("Avatar"),
            UiElement::new("StaticText", Rect::new(80.0, 104.0, 200.0, 22.0)).label("Name"),
            UiElement::new("Button", Rect::new(16.0, 200.0, 100.0, 44.0)).label("Next"),
        ]);
        assert_eq!(labels(&root), ["Avatar", "Name", "Subtitle", "Next"]);
    }

    #[test]
    fn controls_are_one_stop_and_containers_only_speak_when_nothing_inside_does() {
        let root = screen(vec![
            UiElement::new("Button", Rect::new(0.0, 100.0, 200.0, 44.0))
                .label("Sign In")
                .children(vec![
                    UiElement::new("StaticText", Rect::new(10.0, 110.0, 60.0, 20.0))
                        .label("Sign In"),
                ]),
            UiElement::new("Group", Rect::new(0.0, 200.0, 402.0, 100.0))
                .label("Card")
                .children(vec![
                    UiElement::new("StaticText", Rect::new(10.0, 210.0, 60.0, 20.0))
                        .label("Inside"),
                ]),
            UiElement::new("Group", Rect::new(0.0, 400.0, 402.0, 100.0)).label("Combined"),
            UiElement::new("Group", Rect::new(0.0, 500.0, 402.0, 100.0)),
            UiElement::new("StaticText", Rect::new(0.0, 600.0, 0.0, 0.0)).label("No size"),
        ]);
        assert_eq!(labels(&root), ["Sign In", "Inside", "Combined"]);
    }

    #[test]
    fn a_switch_reported_as_its_row_and_its_control_is_read_once() {
        let root = screen(vec![
            UiElement::new("CheckBox", Rect::new(20.0, 299.0, 362.0, 54.0))
                .label("On/Off Labels")
                .value("0")
                .traits(&["switch"]),
            UiElement::new("CheckBox", Rect::new(299.0, 312.0, 63.0, 28.0))
                .label("On/Off Labels")
                .value("0")
                .traits(&["switch"]),
        ]);
        let found = stops(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].element.frame.width, 362.0);
    }

    #[test]
    fn announcements_read_like_voiceover() {
        let say = |e: UiElement| announce(&e).text;
        assert_eq!(
            say(UiElement::new("Button", Rect::default()).label("General")),
            "General, Button"
        );
        assert_eq!(
            say(UiElement::new("CheckBox", Rect::default())
                .label("Bold Text")
                .value("1")
                .traits(&["switch"])),
            "Bold Text, On, Switch button. Double tap to toggle."
        );
        assert_eq!(
            say(UiElement::new("Heading", Rect::default()).label("Vision")),
            "Vision, Heading"
        );
        assert_eq!(
            say(UiElement::new("StaticText", Rect::default())
                .label("Inbox")
                .traits(&["header"])),
            "Inbox, Heading"
        );
        assert_eq!(
            say(UiElement::new("RadioButton", Rect::default())
                .label("Library")
                .traits(&["tabButton", "selected"])),
            "Selected, Library, Tab"
        );
        assert_eq!(
            say(UiElement::new("Button", Rect::default())
                .label("Help")
                .disabled()),
            "Help, Button, Dimmed"
        );
        assert_eq!(
            say(UiElement::new("TextField", Rect::default())
                .value("Search")
                .traits(&["searchField"])),
            "Search, Search field. Double tap to edit."
        );
        let mut dictate = UiElement::new("Button", Rect::default()).label("Dictate");
        dictate.hint = Some("Double-tap to start dictation.".into());
        assert_eq!(
            say(dictate),
            "Dictate, Button. Double-tap to start dictation."
        );
        assert_eq!(say(UiElement::new("Image", Rect::default())), "Image");
        assert_eq!(
            say(UiElement::new("GenericElement", Rect::default())),
            "(nothing to read)"
        );
        let selected = announce(
            &UiElement::new("Button", Rect::default())
                .label("Week")
                .traits(&["selected"]),
        );
        assert_eq!(selected.traits, ["Selected", "Button"]);
        assert_eq!(selected.text, "Selected, Week, Button");
    }

    #[test]
    fn the_order_is_written_for_agents_and_as_json() {
        let text = describe(&settings(), "VoiceOver");
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("VoiceOver's reading order, 8 elements"));
        assert_eq!(lines[4], "4. Settings, Heading · tap 82.5, 141.5");
        assert_eq!(lines.len(), 9);

        let json: serde_json::Value =
            serde_json::from_str(&describe_json(&settings(), "TalkBack")).unwrap();
        assert_eq!(json["reader"], "TalkBack");
        assert_eq!(json["screen"]["width"], 402.0);
        assert_eq!(json["omitted"], 0);
        assert_eq!(json["stops"].as_array().unwrap().len(), 8);
        assert_eq!(json["stops"][3]["heading"], true);
        assert_eq!(json["stops"][3]["announcement"], "Settings, Heading");
        assert_eq!(json["stops"][4]["label"], "General");
        assert_eq!(json["stops"][4]["activation_point"]["y"], 415.0);
        assert!(json["stops"][4].get("value").is_none());

        assert_eq!(
            describe(&screen(Vec::new()), "VoiceOver"),
            "Nothing on screen for VoiceOver to read."
        );
    }

    #[test]
    fn headings_are_marked_for_jumping() {
        let headings: Vec<bool> = stops(&settings()).iter().map(|s| s.is_heading).collect();
        assert_eq!(headings.iter().filter(|h| **h).count(), 1);
        assert!(stops(&settings())[3].is_heading);
    }
}
