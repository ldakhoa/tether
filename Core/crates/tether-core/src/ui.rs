//! Text formatting, the `describe_ui` tree, and finding elements by label or identifier.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::model::{Point, Rect, Size, UiElement};

pub mod format {
    use super::*;

    /// "196" for whole values, "196.5" otherwise, so output stays compact.
    pub fn number(value: f64) -> String {
        let rounded = value.round();
        if (value - rounded).abs() < 0.05 {
            // `as i64` turns -0.0 into 0, as Swift's `Int(_:)` does.
            return (rounded as i64).to_string();
        }
        format!("{value:.1}")
    }

    pub fn point(point: Point) -> String {
        format!("({}, {})", number(point.x), number(point.y))
    }

    pub fn size(size: Size) -> String {
        format!("{}×{}", number(size.width), number(size.height))
    }

    /// `(x,y w×h)`, the frame notation `describe_ui` prints.
    pub fn frame(frame: Rect) -> String {
        let (x, width) = if frame.width < 0.0 {
            (frame.x + frame.width, -frame.width)
        } else {
            (frame.x, frame.width)
        };
        let (y, height) = if frame.height < 0.0 {
            (frame.y + frame.height, -frame.height)
        } else {
            (frame.y, frame.height)
        };
        format!(
            "({},{} {}×{})",
            number(x),
            number(y),
            number(width),
            number(height)
        )
    }

    /// A string on one line, quoted, with a cap so one huge label cannot flood the output.
    pub fn quoted(text: &str, limit: usize) -> String {
        let flat = text.replace('\n', " ").replace('"', "\\\"");
        if flat.chars().count() > limit {
            let cut: String = flat.chars().take(limit).collect();
            return format!("\"{cut}…\"");
        }
        format!("\"{flat}\"")
    }

    /// `quoted` with the usual 120-character cap.
    pub fn q(text: &str) -> String {
        quoted(text, 120)
    }
}

/// Lowercased with accents removed, for comparisons that ignore both (Swift's
/// `.caseInsensitive` plus `.diacriticInsensitive`).
pub fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
}

/// Roles an agent can act on, written the way `role_key` spells them. With `interactive_only`
/// everything else is dropped.
pub const INTERACTIVE_ROLES: &[&str] = &[
    "button",
    "link",
    "textfield",
    "securetextfield",
    "searchfield",
    "searchtextfield",
    "textview",
    "textarea",
    "switch",
    "toggle",
    "slider",
    "stepper",
    "picker",
    "pickerwheel",
    "segmentedcontrol",
    "tab",
    "tabbarbutton",
    "tabbutton",
    "toolbarbutton",
    "menuitem",
    "menubaritem",
    "checkbox",
    "radiobutton",
    "datepicker",
    "key",
    "cell",
    "row",
    "tablerow",
    "outlinerow",
    "popupbutton",
    "menubutton",
    "combobox",
    "disclosuretriangle",
    "incrementarrow",
    "decrementarrow",
    "colorwell",
    "adjustable",
];

/// A role or trait spelled the same whatever the backend called it: lowercase, without an `AX`
/// or `XCUIElementType` prefix, and without spaces, dashes or underscores. `AXButton`,
/// `Button`, `push button` and `XCUIElementTypeButton` all read `button`.
pub fn role_key(role: &str) -> String {
    let lowered: String = role
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect();
    let stripped = lowered
        .strip_prefix("xcuielementtype")
        .or_else(|| lowered.strip_prefix("ax"))
        .unwrap_or(&lowered);
    // macOS calls a button a "push button".
    if stripped == "pushbutton" {
        return "button".to_owned();
    }
    stripped.to_owned()
}

/// Renders the accessibility tree as the compact text `describe_ui` returns.
pub fn describe(root: &UiElement, interactive_only: bool) -> String {
    let mut lines = vec![format!(
        "Screen {} points, origin top-left.",
        format::size(root.frame.size())
    )];
    if interactive_only {
        let all = root.flattened();
        let found: Vec<&UiElement> = all.iter().copied().filter(|e| is_interactive(e)).collect();
        if found.is_empty() {
            lines.push(no_interactive_elements(&all));
        } else {
            lines.extend(found.into_iter().map(|e| line_on(e, root.frame)));
        }
    } else {
        append(root, root.frame, 0, &mut lines);
    }
    lines.join("\n")
}

/// The most elements [`describe_json`] writes; a deeper or wider tree is cut, and says so.
pub const MAX_JSON_ELEMENTS: usize = 3000;
/// The longest label, value, identifier or hint [`describe_json`] writes, in characters.
const MAX_JSON_TEXT: usize = 500;

/// The accessibility tree as JSON, for programs rather than agents (`describe_ui` with
/// `format: "json"`): `{"screen": {width, height}, "root": element}` with each element's
/// `role`, `label`, `value`, `identifier`, `hint` (absent when empty), `frame` (`x`, `y`,
/// `width`, `height` in points, origin top-left), `enabled`, `traits` and `children`. With
/// `interactive_only`, `elements` is a flat list instead of `root`, without `children`. At most
/// [`MAX_JSON_ELEMENTS`] elements are written; `omitted` counts the rest.
pub fn describe_json(root: &UiElement, interactive_only: bool) -> String {
    use serde_json::{Value, json};
    let screen = json!({ "width": root.frame.width, "height": root.frame.height });
    let mut budget = MAX_JSON_ELEMENTS;
    let mut omitted = 0usize;
    let body = if interactive_only {
        let elements: Vec<Value> = root
            .flattened()
            .into_iter()
            .filter(|e| is_interactive(e))
            .filter_map(|e| {
                if budget == 0 {
                    omitted += 1;
                    return None;
                }
                budget -= 1;
                Some(Value::Object(json_element(e)))
            })
            .collect();
        ("elements", Value::Array(elements))
    } else {
        ("root", json_tree(root, 0, &mut budget, &mut omitted))
    };
    let mut object = serde_json::Map::new();
    object.insert("screen".into(), screen);
    object.insert(body.0.into(), body.1);
    object.insert("omitted".into(), json!(omitted));
    Value::Object(object).to_string()
}

/// Nesting deeper than this is cut: no real screen comes near it, and a parser need not recurse
/// without end.
const MAX_JSON_DEPTH: usize = 64;

fn json_tree(
    element: &UiElement,
    depth: usize,
    budget: &mut usize,
    omitted: &mut usize,
) -> serde_json::Value {
    *budget = budget.saturating_sub(1);
    let mut object = json_element(element);
    let mut children = Vec::new();
    for child in &element.children {
        if *budget == 0 || depth + 1 >= MAX_JSON_DEPTH {
            *omitted += child.flattened().len();
            continue;
        }
        children.push(json_tree(child, depth + 1, budget, omitted));
    }
    object.insert("children".into(), serde_json::Value::Array(children));
    serde_json::Value::Object(object)
}

pub(crate) fn checked_state(element: &UiElement, role: &str) -> Option<bool> {
    if element.traits.iter().any(|name| name == "checked") {
        return Some(true);
    }
    let state = match element.value.as_deref()? {
        "1" | "true" => true,
        "0" | "false" => false,
        _ => return None,
    };
    let toggle = |kind: &str| {
        matches!(
            kind,
            "switch" | "toggle" | "checkbox" | "radiobutton" | "checkable"
        )
    };
    (toggle(role) || element.traits.iter().any(|name| toggle(&role_key(name)))).then_some(state)
}

fn json_element(element: &UiElement) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::json;
    let mut object = serde_json::Map::new();
    object.insert("role".into(), json!(element.role));
    for (key, text) in [
        ("label", &element.label),
        ("value", &element.value),
        ("identifier", &element.identifier),
        ("hint", &element.hint),
    ] {
        if let Some(text) = text.as_deref().filter(|t| !t.is_empty()) {
            let cut: String = text.chars().take(MAX_JSON_TEXT).collect();
            object.insert(key.into(), json!(cut));
        }
    }
    object.insert(
        "frame".into(),
        json!({
            "x": element.frame.x,
            "y": element.frame.y,
            "width": element.frame.width,
            "height": element.frame.height,
        }),
    );
    object.insert("enabled".into(), json!(element.is_enabled));
    if let Some(checked) = checked_state(element, &role_key(&element.role)) {
        object.insert("checked".into(), json!(checked));
    }
    object.insert("traits".into(), json!(element.traits));
    object
}

/// Said instead of an empty list, so an agent never mistakes "nothing matched my filter" for
/// "the screen is empty": how many elements there are and what roles they have.
fn no_interactive_elements(all: &[&UiElement]) -> String {
    // The root is the app itself.
    let elements = &all[all.len().min(1)..];
    if elements.is_empty() {
        return "The screen has no elements. The app may still be loading; try again, or take a screenshot."
            .into();
    }
    let mut counts: Vec<(String, usize)> = Vec::new();
    for element in elements {
        match counts.iter_mut().find(|(role, _)| *role == element.role) {
            Some((_, count)) => *count += 1,
            None => counts.push((element.role.clone(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let roles: Vec<String> = counts
        .iter()
        .take(12)
        .map(|(role, count)| format!("{role} ×{count}"))
        .collect();
    format!(
        "No element on this screen looks tappable or editable by role. The screen has {} elements ({}). Call describe_ui without interactive_only to read the whole tree. If the screen shows controls that are not listed, the app draws them outside the accessibility tree (a remote or custom-drawn view): take a screenshot and tap by coordinates.",
        elements.len(),
        roles.join(", ")
    )
}

/// `Button "Sign In" id="sign-in" (24,270 354×50) [selected] disabled`
pub fn line(element: &UiElement) -> String {
    let mut parts = vec![element.role.clone()];
    if let Some(label) = element.label.as_deref().filter(|l| !l.is_empty()) {
        parts.push(format::q(label));
    }
    if let Some(value) = element.value.as_deref().filter(|v| !v.is_empty()) {
        parts.push(format!("value={}", format::q(value)));
    }
    if let Some(identifier) = element.identifier.as_deref().filter(|i| !i.is_empty()) {
        parts.push(format!("id={}", format::q(identifier)));
    }
    parts.push(format::frame(element.frame));
    if !element.traits.is_empty() {
        parts.push(format!("[{}]", element.traits.join(", ")));
    }
    if !element.is_enabled {
        parts.push("disabled".into());
    }
    parts.join(" ")
}

/// A role or trait from the interactive list, on an element that has a size to tap. A control
/// some backends report as a plain group still carries a `button` or `link` trait.
pub(crate) fn is_interactive(element: &UiElement) -> bool {
    let sized = element.frame.width.abs() > 0.0 || element.frame.height.abs() > 0.0;
    sized
        && (INTERACTIVE_ROLES.contains(&role_key(&element.role).as_str())
            || element
                .traits
                .iter()
                .any(|t| INTERACTIVE_ROLES.contains(&role_key(t).as_str())))
}

fn append(element: &UiElement, screen: Rect, depth: usize, lines: &mut Vec<String>) {
    lines.push(format!(
        "{}{}",
        "  ".repeat(depth),
        line_on(element, screen)
    ));
    for child in &element.children {
        append(child, screen, depth + 1, lines);
    }
}

/// [`line`], marked `off-screen` when no part of the element is on `screen`: a screen sliding
/// away during a transition, or content scrolled out of view, which a tap cannot reach.
fn line_on(element: &UiElement, screen: Rect) -> String {
    let frame = element.frame;
    let sized = frame.width > 0.0 && frame.height > 0.0;
    let outside = frame.x + frame.width <= screen.x
        || frame.x >= screen.x + screen.width
        || frame.y + frame.height <= screen.y
        || frame.y >= screen.y + screen.height;
    if sized && outside {
        format!("{} off-screen", line(element))
    } else {
        line(element)
    }
}

/// What an element is looked up by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ElementQuery {
    Label(String),
    Identifier(String),
    /// What the element holds: a field's text, a switch's state, a slider's position. Matched
    /// like a label.
    Value(String),
    /// The kind of element, such as `Button`; `AXButton` and `button` mean the same.
    Role(String),
    All(Box<Selector>),
}

/// Combined predicates apply to the same node. Unlike a single search term they
/// are exact, so a state check cannot silently fall back to a similar control.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Selector {
    pub label: Option<String>,
    pub identifier: Option<String>,
    pub value: Option<String>,
    pub role: Option<String>,
    pub state: Option<String>,
}

pub fn has_state(element: &UiElement, state: &str) -> bool {
    let trait_named = |name: &str| element.traits.iter().any(|t| t.eq_ignore_ascii_case(name));
    let toggle = matches!(
        role_key(&element.role).as_str(),
        "switch" | "checkbox" | "togglebutton" | "radiobutton" | "toggle"
    ) || trait_named("switch");
    let value = element.value.as_deref().map(fold);
    match state {
        "enabled" => element.is_enabled,
        "disabled" => !element.is_enabled,
        "checked" => {
            trait_named("checked")
                || (toggle && matches!(value.as_deref(), Some("1" | "on" | "true" | "checked")))
        }
        "unchecked" => {
            !trait_named("checked")
                && (trait_named("unchecked")
                    || (toggle
                        && matches!(value.as_deref(), Some("0" | "off" | "false" | "unchecked"))))
        }
        "selected" | "focused" => trait_named(state),
        _ => false,
    }
}

impl Selector {
    fn description(&self) -> String {
        [
            ("label", &self.label),
            ("identifier", &self.identifier),
            ("value", &self.value),
            ("role", &self.role),
            ("state", &self.state),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.as_deref().map(|s| format!("{k} {}", format::q(s))))
        .collect::<Vec<_>>()
        .join(", ")
    }

    pub(crate) fn matches(&self, e: &UiElement) -> bool {
        let matches = |want: &Option<String>, actual: &Option<String>| {
            want.as_ref()
                .is_none_or(|w| actual.as_ref().is_some_and(|a| fold(a) == fold(w)))
        };
        matches(&self.identifier, &e.identifier)
            && matches(&self.label, &e.label)
            && matches(&self.value, &e.value)
            && self
                .role
                .as_ref()
                .is_none_or(|role| role_key(&e.role) == role_key(role))
            && self.state.as_ref().is_none_or(|state| has_state(e, state))
    }
}

impl ElementQuery {
    pub fn description(&self) -> String {
        match self {
            Self::All(selector) => selector.description(),
            Self::Label(label) => format!("label {}", format::q(label)),
            Self::Identifier(identifier) => format!("identifier {}", format::q(identifier)),
            Self::Value(value) => format!("value {}", format::q(value)),
            Self::Role(role) => format!("role {}", format::q(role)),
        }
    }

    /// How the activity feed shows it: the label, or `#identifier`.
    pub fn short(&self) -> String {
        match self {
            Self::All(selector) => selector.description(),
            Self::Label(label) => format::quoted(label, 40),
            Self::Identifier(identifier) => format!("#{identifier}"),
            Self::Value(value) => format!("value {}", format::quoted(value, 40)),
            Self::Role(role) => format!("role {role}"),
        }
    }
}

/// A partial label or a normalized match needs the ordinary target search.
pub(crate) fn exact_target(query: &ElementQuery, element: &UiElement) -> bool {
    match query {
        ElementQuery::Identifier(id) => element.identifier.as_ref() == Some(id),
        ElementQuery::Label(label) => element.label.as_ref() == Some(label),
        _ => false,
    }
}

pub(crate) fn contains_web_content(node: &UiElement) -> bool {
    matches!(
        role_key(&node.role).as_str(),
        "webview" | "webarea" | "wkwebview" | "webkitwebview"
    ) || node.traits.iter().any(|t| t == "webContent")
        || node.children.iter().any(contains_web_content)
}

/// Elements that match, outermost first. Exact matches (ignoring case and accents) win; a label
/// with no exact match falls back to a substring match. An element inside another match is
/// dropped, because a button and the text inside it usually share a label and are one target.
pub fn matches<'a>(query: &ElementQuery, root: &'a UiElement) -> Vec<&'a UiElement> {
    match query {
        ElementQuery::All(selector) => collect(root, &|e| selector.matches(e)),
        ElementQuery::Identifier(wanted) => {
            let wanted = fold(wanted);
            collect(root, &|e| {
                e.identifier.as_deref().is_some_and(|v| fold(v) == wanted)
            })
        }
        ElementQuery::Label(wanted) => {
            let found = exact_then_contains(root, wanted, |e| e.label.as_deref());
            if !found.is_empty() {
                return found;
            }
            // A SwiftUI text field has no label and reports its placeholder as its value, so a
            // label that names no element may name a field by what it shows.
            let wanted = fold(wanted);
            collect(root, &|e| {
                is_text_field(e) && e.value.as_deref().is_some_and(|v| fold(v) == wanted)
            })
        }
        ElementQuery::Value(wanted) => exact_then_contains(root, wanted, |e| e.value.as_deref()),
        ElementQuery::Role(wanted) => {
            let wanted = role_key(wanted);
            collect(root, &|e| role_key(&e.role) == wanted)
        }
    }
}

/// A field the user types into: a text field, secure text field, text area or search field.
pub(crate) fn is_text_field(element: &UiElement) -> bool {
    matches!(
        role_key(&element.role).as_str(),
        "textfield"
            | "securetextfield"
            | "textarea"
            | "textview"
            | "searchfield"
            | "searchtextfield"
    )
}

/// A field for a password or another secret, which hides what it holds.
pub(crate) fn is_secure_field(element: &UiElement) -> bool {
    role_key(&element.role) == "securetextfield"
        || element
            .traits
            .iter()
            .any(|name| matches!(role_key(name).as_str(), "secure" | "securetextfield"))
}

/// Whether text typed into `target` may be a secret, so that no result repeats it. When the
/// device does not say which field takes the text, any secure field on the screen might.
pub(crate) fn may_take_a_secret(target: Option<&UiElement>, screen: &UiElement) -> bool {
    let within = target
        .filter(|element| is_text_field(element))
        .unwrap_or(screen);
    within.flattened().into_iter().any(is_secure_field)
}

/// Elements whose text equals `wanted`, ignoring case and accents; failing that, those whose
/// text contains it.
fn exact_then_contains<'a>(
    root: &'a UiElement,
    wanted: &str,
    text: impl Fn(&UiElement) -> Option<&str>,
) -> Vec<&'a UiElement> {
    let wanted = fold(wanted);
    let exact = collect(root, &|e| text(e).is_some_and(|v| fold(v) == wanted));
    if !exact.is_empty() {
        return exact;
    }
    collect(root, &|e| {
        text(e).is_some_and(|v| fold(v).contains(&wanted))
    })
}

/// The single element a tap should go to, or a message listing the candidates.
pub fn resolve<'a>(query: &ElementQuery, root: &'a UiElement) -> Result<&'a UiElement, String> {
    let mut found = matches(query, root);
    if found.len() > 1 {
        // Offscreen duplicates (cells scrolled out of view) are not what the agent means.
        let visible: Vec<&UiElement> = found
            .iter()
            .copied()
            .filter(|e| root.frame.contains(e.center()))
            .collect();
        if !visible.is_empty() {
            found = visible;
        }
    }
    if found.len() > 1 {
        // A screen's title often repeats the label of its main button: text that only names
        // something gives way to an element that can be acted on.
        let actionable: Vec<&UiElement> = found
            .iter()
            .copied()
            .filter(|e| !matches!(role_key(&e.role).as_str(), "heading" | "statictext"))
            .collect();
        if !actionable.is_empty() {
            found = actionable;
        }
    }
    let Some(element) = found.first().copied() else {
        return Err(format!(
            "No element with {} is on screen. Call describe_ui to see what is available.",
            query.description()
        ));
    };
    if found.len() != 1 {
        let list: Vec<String> = found.iter().map(|e| format!("- {}", line(e))).collect();
        return Err(format!(
            "{} matches {} elements:\n{}\nUse the identifier, a more specific label, or x and y.",
            query.description(),
            found.len(),
            list.join("\n")
        ));
    }
    if !root.frame.contains(element.center()) {
        return Err(format!(
            "The element with {} is off screen at {}. Scroll to bring it into view first.",
            query.description(),
            format::frame(element.frame)
        ));
    }
    Ok(element)
}

/// Only trust the field in this read. Multiple focus markers cannot prove which field has the selection.
pub(crate) fn only_focused_field(root: &UiElement, field: &UiElement) -> bool {
    let marked = |e: &UiElement| e.traits.iter().any(|t| t.eq_ignore_ascii_case("focused"));
    marked(field)
        && is_text_field(field)
        && root
            .flattened()
            .into_iter()
            .filter(|e| marked(e))
            .eq([field])
}

/// The element that has keyboard focus, when the device reports it.
pub fn focused(root: &UiElement) -> Option<&UiElement> {
    root.flattened()
        .into_iter()
        .rev()
        .find(|e| e.traits.iter().any(|t| role_key(t) == "focused"))
}

/// An element whose value changed between two reads of the screen, matched by role, label,
/// identifier and position. Returns the element as it is after, and the value it now holds.
pub fn changed_value<'a>(
    before: &UiElement,
    after: &'a UiElement,
) -> Option<(&'a UiElement, String)> {
    let key = |e: &UiElement| {
        (
            e.role.clone(),
            e.label.clone(),
            e.identifier.clone(),
            e.frame.x.round() as i64,
            e.frame.y.round() as i64,
        )
    };
    let earlier: std::collections::HashMap<_, _> = before
        .flattened()
        .into_iter()
        .map(|e| (key(e), e.value.clone().unwrap_or_default()))
        .collect();
    after.flattened().into_iter().find_map(|element| {
        let now = element.value.clone().unwrap_or_default();
        match earlier.get(&key(element)) {
            Some(was) if *was != now => Some((element, now)),
            _ => None,
        }
    })
}

/// `TextField "Email"`: the role and the label or identifier, for a sentence about an element.
pub fn display_name_with_role(element: &UiElement) -> String {
    let named = element
        .label
        .as_deref()
        .filter(|l| !l.is_empty())
        .or_else(|| element.identifier.as_deref().filter(|i| !i.is_empty()));
    match named {
        Some(name) => format!("{} {}", element.role, format::q(name)),
        None => element.role.clone(),
    }
}

pub fn display_name(element: &UiElement) -> String {
    if let Some(label) = element.label.as_deref().filter(|l| !l.is_empty()) {
        return format::q(label);
    }
    if let Some(identifier) = element.identifier.as_deref().filter(|i| !i.is_empty()) {
        return format::q(identifier);
    }
    element.role.clone()
}

fn collect<'a>(root: &'a UiElement, predicate: &dyn Fn(&UiElement) -> bool) -> Vec<&'a UiElement> {
    fn visit<'a>(
        element: &'a UiElement,
        predicate: &dyn Fn(&UiElement) -> bool,
        result: &mut Vec<&'a UiElement>,
    ) {
        if predicate(element) {
            result.push(element);
            return;
        }
        for child in &element.children {
            visit(child, predicate, result);
        }
    }
    let mut result = Vec::new();
    // The root is the whole app; matching it would swallow every other element.
    for child in &root.children {
        visit(child, predicate, &mut result);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_element_with_no_part_on_screen_is_marked() {
        let at = |label: &str, x: f64| UiElement {
            role: "Button".into(),
            label: Some(label.into()),
            frame: Rect::new(x, 100.0, 80.0, 40.0),
            is_enabled: true,
            ..UiElement::default()
        };
        let root = UiElement {
            role: "Application".into(),
            frame: Rect::new(0.0, 0.0, 402.0, 874.0),
            children: vec![at("Leaving", -105.0), at("Partly", -40.0), at("Here", 20.0)],
            ..UiElement::default()
        };
        let text = describe(&root, false);
        assert!(
            text.contains("Button \"Leaving\" (-105,100 80×40) off-screen"),
            "{text}"
        );
        assert!(
            text.contains("Button \"Partly\" (-40,100 80×40)\n"),
            "{text}"
        );
        assert!(describe(&root, true).contains("(-105,100 80×40) off-screen"));
        assert!(text.ends_with("Button \"Here\" (20,100 80×40)"), "{text}");
    }

    fn tree() -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .label("Notes Demo")
            .children(vec![
                UiElement::new("StaticText", Rect::new(24.0, 120.0, 200.0, 34.0))
                    .label("Welcome")
                    .traits(&["header"]),
                UiElement::new("Button", Rect::new(24.0, 270.0, 354.0, 50.0))
                    .label("Sign In")
                    .identifier("sign-in")
                    .children(vec![
                        UiElement::new("StaticText", Rect::new(30.0, 280.0, 60.0, 20.0))
                            .label("Sign In"),
                    ]),
                UiElement::new("Button", Rect::new(24.0, 340.0, 80.0, 44.0))
                    .label("Café")
                    .disabled(),
                UiElement::new("Cell", Rect::new(0.0, 900.0, 402.0, 44.0)).label("Row"),
                UiElement::new("Cell", Rect::new(0.0, 400.0, 402.0, 44.0)).label("Row"),
                UiElement::new("Cell", Rect::new(0.0, 2000.0, 402.0, 44.0)).label("Far"),
            ])
    }

    #[test]
    fn numbers_and_quotes() {
        assert_eq!(format::number(196.0), "196");
        assert_eq!(format::number(196.04), "196");
        assert_eq!(format::number(196.5), "196.5");
        assert_eq!(format::number(-0.01), "0");
        assert_eq!(
            format::frame(Rect::new(24.0, 270.0, 354.0, 50.0)),
            "(24,270 354×50)"
        );
        assert_eq!(format::quoted("a\"b\nc", 120), "\"a\\\"b c\"");
        assert_eq!(format::quoted("abcdef", 3), "\"abc…\"");
    }

    #[test]
    fn describes_the_tree() {
        let text = describe(&tree(), false);
        assert!(text.starts_with(
            "Screen 402×874 points, origin top-left.\nApplication \"Notes Demo\" (0,0 402×874)"
        ));
        assert!(text.contains(
            "\n  Button \"Sign In\" id=\"sign-in\" (24,270 354×50)\n    StaticText \"Sign In\""
        ));
        assert!(text.contains("StaticText \"Welcome\" (24,120 200×34) [header]"));
        assert!(text.contains("Button \"Café\" (24,340 80×44) disabled"));
        let interactive = describe(&tree(), true);
        assert!(!interactive.contains("Welcome"));
        assert!(interactive.contains("\nButton \"Sign In\""));
    }

    /// A settings-like screen as the iOS Simulator reports it: SwiftUI controls come through as
    /// groups carrying a `button` trait, a text view is a `TextArea`, list entries are `Row`s.
    fn simulator_screen() -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .label("Settings")
            .children(vec![
                UiElement::new("Heading", Rect::new(24.0, 80.0, 200.0, 34.0)).label("General"),
                UiElement::new("Group", Rect::new(24.0, 200.0, 354.0, 44.0))
                    .label("Notifications")
                    .traits(&["button"]),
                UiElement::new("TextArea", Rect::new(24.0, 260.0, 354.0, 120.0))
                    .label("Notes")
                    .value("hello"),
                UiElement::new("Row", Rect::new(0.0, 400.0, 402.0, 44.0)).label("Privacy"),
                UiElement::new("AXButton", Rect::new(24.0, 800.0, 100.0, 44.0)).label("Done"),
                UiElement::new("StaticText", Rect::new(24.0, 460.0, 300.0, 20.0))
                    .label("Version 1.0"),
            ])
    }

    #[test]
    fn json_keeps_the_tree_and_every_field() {
        let screen =
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
                UiElement::new("Button", Rect::new(24.0, 270.0, 354.0, 50.0))
                    .label("Sign In <b>")
                    .identifier("sign-in"),
            ]);
        let value: serde_json::Value =
            serde_json::from_str(&describe_json(&screen, false)).unwrap();
        assert_eq!(
            value["screen"],
            serde_json::json!({"width": 402.0, "height": 874.0})
        );
        assert_eq!(value["omitted"], 0);
        let button = &value["root"]["children"][0];
        assert_eq!(button["role"], "Button");
        assert_eq!(button["label"], "Sign In <b>");
        assert_eq!(button["identifier"], "sign-in");
        assert!(button.get("value").is_none());
        assert_eq!(
            button["frame"],
            serde_json::json!({"x": 24.0, "y": 270.0, "width": 354.0, "height": 50.0})
        );
        assert_eq!(button["enabled"], true);
        assert!(button.get("checked").is_none());
        let toggle = UiElement::new("Button", screen.frame)
            .traits(&["switch"])
            .value("0");
        assert_eq!(json_element(&toggle)["checked"], false);
        assert_eq!(button["children"], serde_json::json!([]));

        let flat: serde_json::Value =
            serde_json::from_str(&describe_json(&simulator_screen(), true)).unwrap();
        let labels: Vec<&str> = flat["elements"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["label"].as_str())
            .collect();
        assert!(labels.contains(&"Done"), "{labels:?}");
        assert!(flat.get("root").is_none());
    }

    #[test]
    fn json_stops_at_its_element_limit_and_counts_the_rest() {
        let rows: Vec<UiElement> = (0..MAX_JSON_ELEMENTS + 10)
            .map(|i| UiElement::new("Cell", Rect::new(0.0, i as f64, 10.0, 1.0)))
            .collect();
        let screen = UiElement::new("Application", Rect::new(0.0, 0.0, 10.0, 10.0)).children(rows);
        let value: serde_json::Value =
            serde_json::from_str(&describe_json(&screen, false)).unwrap();
        let written = value["root"]["children"].as_array().unwrap().len();
        assert_eq!(written, MAX_JSON_ELEMENTS - 1);
        assert_eq!(value["omitted"], 11);
    }

    #[test]
    fn interactive_only_never_comes_back_empty_without_saying_why() {
        let screen =
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
                UiElement::new("Group", Rect::new(0.0, 0.0, 402.0, 400.0)),
                UiElement::new("Group", Rect::new(0.0, 400.0, 402.0, 400.0)),
                UiElement::new("StaticText", Rect::new(24.0, 460.0, 300.0, 20.0)).label("Hi"),
            ]);
        let text = describe(&screen, true);
        assert_eq!(
            text,
            "Screen 402×874 points, origin top-left.\nNo element on this screen looks tappable or editable by role. The screen has 3 elements (Group ×2, StaticText ×1). Call describe_ui without interactive_only to read the whole tree. If the screen shows controls that are not listed, the app draws them outside the accessibility tree (a remote or custom-drawn view): take a screenshot and tap by coordinates."
        );
        let empty = describe(
            &UiElement::new("Application", Rect::new(0.0, 0.0, 10.0, 10.0)),
            true,
        );
        assert!(empty.contains("The screen has no elements."), "{empty}");
    }

    #[test]
    fn roles_compare_without_prefixes_or_spacing() {
        for spelling in [
            "Button",
            "AXButton",
            "push button",
            "XCUIElementTypeButton",
            "BUTTON",
        ] {
            assert_eq!(role_key(spelling), "button", "{spelling}");
        }
        assert_eq!(role_key("AXPopUpButton"), "popupbutton");
        assert_eq!(role_key("text-field"), "textfield");
    }

    #[test]
    fn resolves_elements() {
        let root = tree();
        let sign_in = resolve(&ElementQuery::Label("sign in".into()), &root).unwrap();
        assert_eq!(sign_in.role, "Button", "the outer match wins");
        assert_eq!(
            resolve(&ElementQuery::Identifier("SIGN-IN".into()), &root)
                .unwrap()
                .role,
            "Button"
        );
        assert_eq!(
            resolve(&ElementQuery::Label("cafe".into()), &root)
                .unwrap()
                .role,
            "Button",
            "accents ignored"
        );
        assert_eq!(
            resolve(&ElementQuery::Label("elcom".into()), &root)
                .unwrap()
                .role,
            "StaticText",
            "substring"
        );
        assert_eq!(
            resolve(&ElementQuery::Label("row".into()), &root)
                .unwrap()
                .frame
                .y,
            400.0,
            "visible one wins"
        );
        assert_eq!(
            resolve(&ElementQuery::Label("nope".into()), &root).unwrap_err(),
            "No element with label \"nope\" is on screen. Call describe_ui to see what is available."
        );
        assert_eq!(
            resolve(&ElementQuery::Label("far".into()), &root).unwrap_err(),
            "The element with label \"far\" is off screen at (0,2000 402×44). Scroll to bring it into view first."
        );
        let ambiguous =
            UiElement::new("Application", Rect::new(0.0, 0.0, 100.0, 100.0)).children(vec![
                UiElement::new("Button", Rect::new(0.0, 0.0, 10.0, 10.0)).label("OK"),
                UiElement::new("Button", Rect::new(20.0, 0.0, 10.0, 10.0)).label("OK"),
            ]);
        assert_eq!(
            resolve(&ElementQuery::Label("OK".into()), &ambiguous).unwrap_err(),
            "label \"OK\" matches 2 elements:\n- Button \"OK\" (0,0 10×10)\n- Button \"OK\" (20,0 10×10)\nUse the identifier, a more specific label, or x and y."
        );
    }

    #[test]
    fn a_label_that_matches_nothing_finds_a_text_field_by_its_placeholder() {
        let screen = |extra: Vec<UiElement>| {
            let mut children = vec![
                UiElement::new("TextField", Rect::new(0.0, 0.0, 300.0, 40.0)).value("Full name"),
                UiElement::new("SecureTextField", Rect::new(0.0, 50.0, 300.0, 40.0))
                    .value("Password"),
                UiElement::new("SearchField", Rect::new(0.0, 100.0, 300.0, 40.0)).value("Search"),
                UiElement::new("TextArea", Rect::new(0.0, 150.0, 300.0, 40.0)).value("Notes"),
                UiElement::new("Switch", Rect::new(0.0, 200.0, 50.0, 40.0)).value("Remember"),
            ];
            children.extend(extra);
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
        };
        let root = screen(vec![]);
        for (wanted, role) in [
            ("Full name", "TextField"),
            ("password", "SecureTextField"),
            ("SEARCH", "SearchField"),
            ("notes", "TextArea"),
        ] {
            let found = resolve(&ElementQuery::Label(wanted.into()), &root).unwrap();
            assert_eq!(found.role, role, "{wanted}");
        }
        // Only a whole value counts, and only on a field: not part of one, not another control.
        for wanted in ["Full", "Remember"] {
            assert!(
                resolve(&ElementQuery::Label(wanted.into()), &root).is_err(),
                "{wanted}"
            );
        }
        // A real label match wins, even a partial one, over a field's value.
        let labelled = screen(vec![
            UiElement::new("Button", Rect::new(0.0, 250.0, 100.0, 40.0)).label("Full name help"),
        ]);
        assert_eq!(
            resolve(&ElementQuery::Label("Full name".into()), &labelled)
                .unwrap()
                .role,
            "Button"
        );
        let exact = screen(vec![
            UiElement::new("Button", Rect::new(0.0, 250.0, 100.0, 40.0)).label("Full name"),
        ]);
        assert_eq!(
            matches(&ElementQuery::Label("full name".into()), &exact).len(),
            1
        );
    }
}

#[cfg(test)]
mod actionable_tests {
    use super::*;
    use crate::model::Rect;

    #[test]
    fn a_button_wins_over_a_title_with_the_same_label() {
        let root = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Heading", Rect::new(16.0, 120.0, 247.0, 42.0)).label("Create Account"),
            UiElement::new("Button", Rect::new(16.0, 636.0, 370.0, 54.0)).label("Create Account"),
        ]);
        let found = resolve(&ElementQuery::Label("Create Account".into()), &root).unwrap();
        assert_eq!(found.role, "Button");

        // Two elements that can both be acted on are still ambiguous.
        let two = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(16.0, 120.0, 100.0, 44.0)).label("Save"),
            UiElement::new("Button", Rect::new(16.0, 636.0, 100.0, 44.0)).label("Save"),
        ]);
        assert!(resolve(&ElementQuery::Label("Save".into()), &two).is_err());

        // Text alone is still found.
        let text = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("StaticText", Rect::new(16.0, 120.0, 100.0, 44.0)).label("Welcome"),
        ]);
        assert_eq!(
            resolve(&ElementQuery::Label("Welcome".into()), &text)
                .unwrap()
                .role,
            "StaticText"
        );
    }

    #[test]
    fn a_switch_that_spans_a_row_is_tapped_at_its_trailing_end() {
        let mut row = UiElement::new("CheckBox", Rect::new(16.0, 547.0, 370.0, 54.0));
        row.traits = vec!["switch".into()];
        assert_eq!(row.tap_point(), crate::model::Point::new(341.0, 574.0));
        let mut small = UiElement::new("CheckBox", Rect::new(300.0, 547.0, 60.0, 32.0));
        small.traits = vec!["switch".into()];
        assert_eq!(small.tap_point(), small.center());
        let button = UiElement::new("Button", Rect::new(16.0, 547.0, 370.0, 54.0));
        assert_eq!(button.tap_point(), button.center());
    }

    #[test]
    fn a_path_with_corners_has_a_shortest_duration_and_a_line_has_none() {
        use crate::device::stroke_min_duration;
        use crate::model::Point;
        use std::time::Duration;
        let line = [Point::new(0.0, 0.0), Point::new(0.0, 400.0)];
        assert_eq!(stroke_min_duration(&line), Duration::ZERO);
        let square = [
            Point::new(100.0, 300.0),
            Point::new(300.0, 300.0),
            Point::new(300.0, 500.0),
            Point::new(100.0, 500.0),
            Point::new(100.0, 300.0),
        ];
        assert_eq!(stroke_min_duration(&square), Duration::from_millis(1380));
    }
}
