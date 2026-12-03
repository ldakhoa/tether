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

/// Roles an agent can act on. With `interactive_only` everything else is dropped.
pub const INTERACTIVE_ROLES: &[&str] = &[
    "button",
    "link",
    "textfield",
    "securetextfield",
    "searchfield",
    "textview",
    "switch",
    "toggle",
    "slider",
    "stepper",
    "picker",
    "pickerwheel",
    "segmentedcontrol",
    "tab",
    "tabbarbutton",
    "menuitem",
    "checkbox",
    "radiobutton",
    "datepicker",
    "key",
    "cell",
    "popupbutton",
    "menubutton",
    "combobox",
];

/// Renders the accessibility tree as the compact text `describe_ui` returns.
pub fn describe(root: &UiElement, interactive_only: bool) -> String {
    let mut lines = vec![format!(
        "Screen {} points, origin top-left.",
        format::size(root.frame.size())
    )];
    if interactive_only {
        lines.extend(
            root.flattened()
                .into_iter()
                .filter(|e| is_interactive(e))
                .map(line),
        );
    } else {
        append(root, 0, &mut lines);
    }
    lines.join("\n")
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

fn is_interactive(element: &UiElement) -> bool {
    INTERACTIVE_ROLES.contains(&element.role.to_lowercase().as_str())
        && (element.frame.width > 0.0 || element.frame.height > 0.0)
}

fn append(element: &UiElement, depth: usize, lines: &mut Vec<String>) {
    lines.push(format!("{}{}", "  ".repeat(depth), line(element)));
    for child in &element.children {
        append(child, depth + 1, lines);
    }
}

/// What an element is looked up by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ElementQuery {
    Label(String),
    Identifier(String),
}

impl ElementQuery {
    pub fn description(&self) -> String {
        match self {
            Self::Label(label) => format!("label {}", format::q(label)),
            Self::Identifier(identifier) => format!("identifier {}", format::q(identifier)),
        }
    }

    /// How the activity feed shows it: the label, or `#identifier`.
    pub fn short(&self) -> String {
        match self {
            Self::Label(label) => format::quoted(label, 40),
            Self::Identifier(identifier) => format!("#{identifier}"),
        }
    }
}

/// Elements that match, outermost first. Exact matches (ignoring case and accents) win; a label
/// with no exact match falls back to a substring match. An element inside another match is
/// dropped, because a button and the text inside it usually share a label and are one target.
pub fn matches<'a>(query: &ElementQuery, root: &'a UiElement) -> Vec<&'a UiElement> {
    match query {
        ElementQuery::Identifier(wanted) => {
            let wanted = fold(wanted);
            collect(root, &|e| {
                e.identifier.as_deref().is_some_and(|v| fold(v) == wanted)
            })
        }
        ElementQuery::Label(wanted) => {
            let wanted = fold(wanted);
            let exact = collect(root, &|e| {
                e.label.as_deref().is_some_and(|v| fold(v) == wanted)
            });
            if !exact.is_empty() {
                return exact;
            }
            collect(root, &|e| {
                e.label
                    .as_deref()
                    .is_some_and(|v| fold(v).contains(&wanted))
            })
        }
    }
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
}
