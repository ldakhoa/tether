//! What kind of thing an element is, whichever backend reported it. The simulator spells roles
//! the macOS way (`Button`, `StaticText`, `CheckBox` with a `switch` trait for a switch,
//! `GenericElement`); physical devices use XCUITest's names. Both go through
//! [`role_key`](crate::ui::role_key), so `XCUIElementTypeButton` and `AXButton` read the same.

use crate::model::UiElement;
use crate::ui::{INTERACTIVE_ROLES, role_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Something to act on: a button, link, switch, slider, cell, tab, key, ….
    Control,
    /// A text field, search field or text view.
    TextInput,
    Text,
    Image,
    /// Holds other elements: the window, a group, a list, a toolbar.
    Container,
    /// Anything else, such as a status bar item or a progress indicator.
    Other,
}

const TEXT_INPUTS: &[&str] = &[
    "textfield",
    "securetextfield",
    "searchfield",
    "searchtextfield",
    "textview",
    "textarea",
    "combobox",
];

const TEXTS: &[&str] = &["statictext", "heading", "text", "label"];

const IMAGES: &[&str] = &["image", "icon"];

const CONTAINERS: &[&str] = &[
    "application",
    "window",
    "group",
    "other",
    "unknown",
    "scrollarea",
    "scrollview",
    "table",
    "outline",
    "list",
    "collection",
    "collectionview",
    "layoutarea",
    "splitgroup",
    "tabgroup",
    "tabbar",
    "toolbar",
    "navigationbar",
    "webarea",
    "webview",
    "browser",
    "sheet",
    "alert",
    "dialog",
    "keyboard",
    "statusbar",
];

/// Traits that make any element a control, as a SwiftUI control reported as a group carries.
const CONTROL_TRAITS: &[&str] = &[
    "button",
    "link",
    "switch",
    "toggle",
    "tabbutton",
    "adjustable",
];

pub fn kind(element: &UiElement) -> Kind {
    let role = role_key(&element.role);
    if TEXT_INPUTS.contains(&role.as_str()) || has_any_trait(element, TEXT_INPUTS) {
        return Kind::TextInput;
    }
    if INTERACTIVE_ROLES.contains(&role.as_str()) || has_any_trait(element, CONTROL_TRAITS) {
        return Kind::Control;
    }
    if TEXTS.contains(&role.as_str()) {
        return Kind::Text;
    }
    if IMAGES.contains(&role.as_str()) || has_trait(element, "image") {
        return Kind::Image;
    }
    if CONTAINERS.contains(&role.as_str()) {
        return Kind::Container;
    }
    Kind::Other
}

/// A control or a field: something a person acts on.
pub fn is_interactive(element: &UiElement) -> bool {
    matches!(kind(element), Kind::Control | Kind::TextInput)
}

pub fn has_trait(element: &UiElement, wanted: &str) -> bool {
    element.traits.iter().any(|t| role_key(t) == wanted)
}

fn has_any_trait(element: &UiElement, wanted: &[&str]) -> bool {
    element
        .traits
        .iter()
        .any(|t| wanted.contains(&role_key(t).as_str()))
}

pub fn is_heading(element: &UiElement) -> bool {
    role_key(&element.role) == "heading"
        || has_trait(element, "header")
        || has_trait(element, "heading")
}

pub fn is_switch(element: &UiElement) -> bool {
    let role = role_key(&element.role);
    role == "switch"
        || role == "toggle"
        || has_trait(element, "switch")
        || has_trait(element, "toggle")
}

pub fn is_adjustable(element: &UiElement) -> bool {
    let role = role_key(&element.role);
    matches!(
        role.as_str(),
        "slider" | "adjustable" | "stepper" | "pickerwheel" | "incrementor"
    ) || has_trait(element, "adjustable")
}

pub fn is_search_field(element: &UiElement) -> bool {
    let role = role_key(&element.role);
    role == "searchfield" || role == "searchtextfield" || has_trait(element, "searchfield")
}

/// A keyboard key: Apple draws the keyboard, so the audit leaves keys alone.
pub fn is_key(element: &UiElement) -> bool {
    role_key(&element.role) == "key"
}

fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

/// The element's own label, trimmed; `None` when it has none.
pub fn own_label(element: &UiElement) -> Option<&str> {
    trimmed(element.label.as_deref())
}

/// The label VoiceOver reads: the element's own, or for a control without one, the labels of
/// the text inside it, as VoiceOver reads a control's content.
pub fn label(element: &UiElement) -> Option<String> {
    if let Some(own) = own_label(element) {
        return Some(own.to_owned());
    }
    if !is_interactive(element) {
        return None;
    }
    let inner: Vec<&str> = element
        .flattened()
        .into_iter()
        .skip(1)
        .filter_map(|e| own_label(e))
        .collect();
    (!inner.is_empty()).then(|| inner.join(", "))
}

pub fn value(element: &UiElement) -> Option<&str> {
    trimmed(element.value.as_deref())
}

/// Whether VoiceOver has anything to read for the element.
pub fn says_something(element: &UiElement) -> bool {
    label(element).is_some() || value(element).is_some()
}

/// The kind of element as VoiceOver names it after the label and value, if it names it.
pub fn spoken_kind(element: &UiElement) -> Option<&'static str> {
    let role = role_key(&element.role);
    if is_switch(element) {
        return Some("Switch button");
    }
    if is_search_field(element) {
        return Some("Search field");
    }
    if role == "securetextfield" || has_trait(element, "securetextfield") {
        return Some("Secure text field");
    }
    if kind(element) == Kind::TextInput {
        return Some("Text field");
    }
    if is_adjustable(element) {
        return Some("Adjustable");
    }
    if matches!(role.as_str(), "tab" | "tabbutton" | "tabbarbutton")
        || has_trait(element, "tabbutton")
    {
        return Some("Tab");
    }
    if role == "link" || has_trait(element, "link") {
        return Some("Link");
    }
    if role == "popupbutton" {
        return Some("Pop up button");
    }
    if role == "checkbox" {
        return Some("Checkbox");
    }
    if matches!(
        role.as_str(),
        "button"
            | "radiobutton"
            | "toolbarbutton"
            | "menubutton"
            | "menuitem"
            | "menubaritem"
            | "disclosuretriangle"
            | "incrementarrow"
            | "decrementarrow"
    ) || has_trait(element, "button")
    {
        return Some("Button");
    }
    if role == "heading" {
        return Some("Heading");
    }
    if kind(element) == Kind::Image {
        return Some("Image");
    }
    None
}

/// The word an element's role is spoken as, lower case, for spotting a label that repeats it
/// ("Close button" on a button).
pub fn role_word(element: &UiElement) -> Option<&'static str> {
    match spoken_kind(element)? {
        "Button" | "Pop up button" => Some("button"),
        "Link" => Some("link"),
        "Tab" => Some("tab"),
        "Image" => Some("image"),
        "Checkbox" => Some("checkbox"),
        "Switch button" => Some("switch"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Rect;

    fn element(role: &str, traits: &[&str]) -> UiElement {
        UiElement::new(role, Rect::new(0.0, 0.0, 10.0, 10.0)).traits(traits)
    }

    #[test]
    fn kinds_cover_both_backends_spellings() {
        assert_eq!(kind(&element("Button", &[])), Kind::Control);
        assert_eq!(kind(&element("XCUIElementTypeButton", &[])), Kind::Control);
        assert_eq!(kind(&element("CheckBox", &["switch"])), Kind::Control);
        assert_eq!(kind(&element("Group", &["button"])), Kind::Control);
        assert_eq!(
            kind(&element("TextField", &["searchField"])),
            Kind::TextInput
        );
        assert_eq!(
            kind(&element("XCUIElementTypeSearchField", &[])),
            Kind::TextInput
        );
        assert_eq!(kind(&element("StaticText", &[])), Kind::Text);
        assert_eq!(kind(&element("Heading", &[])), Kind::Text);
        assert_eq!(kind(&element("Image", &[])), Kind::Image);
        assert_eq!(kind(&element("Group", &[])), Kind::Container);
        assert_eq!(kind(&element("GenericElement", &[])), Kind::Other);
    }

    #[test]
    fn a_control_without_a_label_reads_the_text_inside_it() {
        let button = element("Button", &[]).children(vec![
            UiElement::new("StaticText", Rect::default()).label("Sign"),
            UiElement::new("StaticText", Rect::default()).label(" In "),
        ]);
        assert_eq!(label(&button).as_deref(), Some("Sign, In"));
        let group = element("Group", &[]).children(vec![
            UiElement::new("StaticText", Rect::default()).label("Inside"),
        ]);
        assert_eq!(label(&group), None);
        assert!(!says_something(&element("Button", &[]).label("  ")));
    }
}
