//! The checks the audit runs on one screen, from its accessibility tree and, for contrast, its
//! pixels. Everything here is pure: [`super::run`] reads the device and calls [`audit`].
//!
//! The checks are tuned to stay quiet on Apple's own apps, which are a fair picture of what a
//! well-labelled screen looks like in the tree: a check that fires on Settings is more likely
//! wrong than Settings is.

use std::collections::HashMap;

use super::contrast::{self, NoEstimate};
use super::pixels::Pixels;
use super::roles::{self, Kind};
use super::voiceover::{contains, has_area, intersects, normalized, overlap};
use crate::model::{Rect, UiElement};
use crate::ui::{ElementQuery, fold, format, matches};

/// How much an issue gets in the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Blocks someone: a control VoiceOver cannot name, text that is hard to read at all.
    Error,
    /// Makes the screen harder to use for some people.
    Warning,
    /// Worth a look; often fine.
    Notice,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Notice => "notice",
        }
    }
}

/// Which check found an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Check {
    Label,
    TouchTarget,
    Contrast,
    Image,
    DuplicateLabel,
    LargeText,
}

impl Check {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Label => "label",
            Self::TouchTarget => "touch-target",
            Self::Contrast => "contrast",
            Self::Image => "image",
            Self::DuplicateLabel => "duplicate-label",
            Self::LargeText => "large-text",
        }
    }
}

/// An element an issue is about, as the tree reported it (upright device points).
#[derive(Debug, Clone, PartialEq)]
pub struct AuditElement {
    pub role: String,
    pub label: Option<String>,
    pub identifier: Option<String>,
    pub frame: Rect,
}

impl AuditElement {
    pub fn from(element: &UiElement) -> Self {
        Self {
            role: element.role.clone(),
            label: roles::label(element),
            identifier: element.identifier.clone().filter(|i| !i.is_empty()),
            frame: normalized(element.frame),
        }
    }

    /// `Button "Close" (10,20 30×30)`.
    pub fn describe(&self) -> String {
        let mut text = self.role.clone();
        if let Some(label) = &self.label {
            text.push(' ');
            text.push_str(&format::q(label));
        } else if let Some(identifier) = &self.identifier {
            text.push_str(&format!(" #{identifier}"));
        }
        text.push(' ');
        text.push_str(&format::frame(self.frame));
        text
    }
}

/// One problem on the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    /// Unique within one report, e.g. `touch-target-2`.
    pub id: String,
    pub check: Check,
    pub severity: Severity,
    /// The element the issue is about first; for duplicate labels, every element that shares one.
    pub elements: Vec<AuditElement>,
    /// What is wrong, in a short sentence.
    pub title: String,
    /// Why it matters to someone using the app.
    pub why: String,
    /// What to change.
    pub fix: String,
    /// Measurements behind the finding, e.g. "Estimated 2.8:1, #999999 on #FFFFFF".
    pub detail: Option<String>,
    /// Set when the finding rests on an estimate (contrast from pixels).
    pub estimated: bool,
}

/// What one run of the audit found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuditReport {
    /// Errors first, then warnings, then notices; within a severity, top to bottom.
    pub issues: Vec<Issue>,
    /// Elements on screen the checks looked at.
    pub elements_checked: usize,
    /// Text elements whose contrast was estimated.
    pub contrast_checked: usize,
    /// Things worth knowing about how the audit ran: a check that was skipped and why.
    pub notes: Vec<String>,
}

impl AuditReport {
    pub fn count(&self, severity: Severity) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == severity)
            .count()
    }

    /// Puts issues in report order and numbers them.
    pub(crate) fn finish(&mut self) {
        self.issues.sort_by(|a, b| {
            let top = |i: &Issue| i.elements.first().map_or(0.0, |e| e.frame.y);
            let left = |i: &Issue| i.elements.first().map_or(0.0, |e| e.frame.x);
            a.severity
                .cmp(&b.severity)
                .then(top(a).total_cmp(&top(b)))
                .then(left(a).total_cmp(&left(b)))
        });
        let mut counts: HashMap<Check, usize> = HashMap::new();
        for issue in &mut self.issues {
            let n = counts.entry(issue.check).or_insert(0);
            *n += 1;
            issue.id = format!("{}-{n}", issue.check.as_str());
        }
    }

    /// Keeps the issues that touch `scope`.
    pub fn restrict(&mut self, scope: &Scope, root: &UiElement) -> Result<(), String> {
        let Some(areas) = scope.areas(root)? else {
            return Ok(());
        };
        self.issues.retain(|issue| {
            issue
                .elements
                .iter()
                .any(|e| areas.iter().any(|area| intersects(*area, e.frame)))
        });
        Ok(())
    }

    /// The report as an agent reads it.
    pub fn text(&self) -> String {
        let mut lines = vec![self.summary()];
        for severity in [Severity::Error, Severity::Warning, Severity::Notice] {
            let issues: Vec<&Issue> = self
                .issues
                .iter()
                .filter(|i| i.severity == severity)
                .collect();
            if issues.is_empty() {
                continue;
            }
            lines.push(String::new());
            lines.push(format!(
                "{}:",
                match severity {
                    Severity::Error => "Errors",
                    Severity::Warning => "Warnings",
                    Severity::Notice => "Notices",
                }
            ));
            for issue in issues {
                let elements: Vec<String> =
                    issue.elements.iter().map(AuditElement::describe).collect();
                lines.push(format!(
                    "- [{}] {}: {}",
                    issue.id,
                    issue.title,
                    elements.join("; ")
                ));
                if let Some(detail) = &issue.detail {
                    lines.push(format!(
                        "  {detail}{}",
                        if issue.estimated { " (estimate)" } else { "" }
                    ));
                }
                lines.push(format!("  Why: {}", issue.why));
                lines.push(format!("  Fix: {}", issue.fix));
            }
        }
        if !self.notes.is_empty() {
            lines.push(String::new());
            lines.extend(self.notes.iter().map(|n| format!("Note: {n}")));
        }
        lines.join("\n")
    }

    /// "2 errors, 1 warning, no notices among 41 elements."
    pub fn summary(&self) -> String {
        let count = |n: usize, one: &str, many: &str| match n {
            0 => format!("no {many}"),
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        format!(
            "Accessibility audit: {}, {}, {} among {} elements on screen.",
            count(self.count(Severity::Error), "error", "errors"),
            count(self.count(Severity::Warning), "warning", "warnings"),
            count(self.count(Severity::Notice), "notice", "notices"),
            self.elements_checked
        )
    }
}

/// The part of the screen an audit reports on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scope {
    /// A rectangle in device points.
    pub area: Option<Rect>,
    /// Elements that match, with everything inside them.
    pub element: Option<ElementQuery>,
}

impl Scope {
    /// The rectangles to keep issues in, or `None` for the whole screen.
    fn areas(&self, root: &UiElement) -> Result<Option<Vec<Rect>>, String> {
        let mut areas: Option<Vec<Rect>> = self.area.map(|a| vec![normalized(a)]);
        if let Some(query) = &self.element {
            let found: Vec<Rect> = matches(query, root)
                .iter()
                .map(|e| normalized(e.frame))
                .collect();
            if found.is_empty() {
                return Err(format!(
                    "No element with {} is on screen. Call describe_ui to see what is available.",
                    query.description()
                ));
            }
            areas = Some(match areas {
                // Both: the parts of the matches inside the area.
                Some(area) => found
                    .into_iter()
                    .filter_map(|f| intersection(f, area[0]))
                    .collect(),
                None => found,
            });
        }
        Ok(areas)
    }
}

fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
}

/// The screen's pixels for the contrast check, with how many there are per point.
#[derive(Debug, Clone, Copy)]
pub struct Screen<'a> {
    pub pixels: &'a Pixels,
    pub scale: f64,
}

/// Apple's minimum touch target (Human Interface Guidelines), in points.
pub const RECOMMENDED_TARGET: f64 = 44.0;
/// WCAG 2.2's minimum target size (success criterion 2.5.8), in points.
pub const MINIMUM_TARGET: f64 = 24.0;

/// Runs every check on `root`, the whole screen. Contrast is checked when `screen` is given.
pub fn audit(root: &UiElement, screen: Option<Screen<'_>>) -> AuditReport {
    let nodes = walk(root);
    let mut report = AuditReport {
        elements_checked: nodes.iter().filter(|n| n.visible).count(),
        ..AuditReport::default()
    };
    check_labels(&nodes, &mut report.issues);
    check_targets(&nodes, normalized(root.frame), &mut report.issues);
    check_images(&nodes, &mut report.issues);
    check_duplicates(&nodes, &mut report.issues);
    if let Some(screen) = screen {
        check_contrast(&nodes, screen, &mut report);
    }
    report.finish();
    report
}

/// An element with what the checks need to know about where it sits.
struct Node<'a> {
    element: &'a UiElement,
    kind: Kind,
    /// The nearest control or field that holds it: VoiceOver reads the element as part of that.
    control_above: Option<&'a UiElement>,
    /// Some of it is on the screen.
    visible: bool,
    /// All of it is on the screen.
    on_screen: bool,
    /// It holds text or a labelled control, so contrast is read there rather than here.
    holds_text: bool,
}

fn walk(root: &UiElement) -> Vec<Node<'_>> {
    let screen = normalized(root.frame);
    let whole = !has_area(screen);
    let mut nodes = Vec::new();
    for child in &root.children {
        visit(child, None, screen, whole, &mut nodes);
    }
    nodes
}

fn visit<'a>(
    element: &'a UiElement,
    control_above: Option<&'a UiElement>,
    screen: Rect,
    whole: bool,
    nodes: &mut Vec<Node<'a>>,
) {
    let kind = roles::kind(element);
    let area = has_area(element.frame);
    nodes.push(Node {
        element,
        kind,
        control_above,
        visible: area && (whole || intersects(element.frame, screen)),
        on_screen: area && (whole || contains(screen, element.frame)),
        holds_text: element
            .flattened()
            .into_iter()
            .skip(1)
            .any(|e| is_text_like(e) && roles::own_label(e).is_some()),
    });
    let above = if matches!(kind, Kind::Control | Kind::TextInput) {
        Some(element)
    } else {
        control_above
    };
    for child in &element.children {
        visit(child, above, screen, whole, nodes);
    }
}

fn is_text_like(element: &UiElement) -> bool {
    matches!(roles::kind(element), Kind::Text | Kind::Control) && !roles::is_key(element)
}

/// A control or field VoiceOver stops on by itself (not part of another control).
fn is_own_control(node: &Node) -> bool {
    matches!(node.kind, Kind::Control | Kind::TextInput)
        && node.control_above.is_none()
        && node.visible
        && !roles::is_key(node.element)
}

fn issue(
    check: Check,
    severity: Severity,
    element: &UiElement,
    title: impl Into<String>,
    why: &str,
    fix: impl Into<String>,
) -> Issue {
    Issue {
        id: String::new(),
        check,
        severity,
        elements: vec![AuditElement::from(element)],
        title: title.into(),
        why: why.to_owned(),
        fix: fix.into(),
        detail: None,
        estimated: false,
    }
}

// MARK: Labels

fn check_labels(nodes: &[Node], issues: &mut Vec<Issue>) {
    for node in nodes.iter().filter(|n| is_own_control(n)) {
        let element = node.element;
        let label = roles::label(element);
        let Some(label) = label else {
            // A field that shows a placeholder is read by it.
            if node.kind == Kind::TextInput && roles::value(element).is_some() {
                continue;
            }
            let (title, fix) = if node.kind == Kind::TextInput {
                (
                    "Text field without a label",
                    "Give the field an accessibility label naming what goes in it, such as \"Email\"; a placeholder alone disappears once someone types.",
                )
            } else {
                (
                    "Control without a label",
                    "Set an accessibility label that says what the control does, such as \"Close\" or \"Add to favourites\". For an icon-only button, label the button, not the image.",
                )
            };
            let mut found = issue(
                Check::Label,
                Severity::Error,
                element,
                title,
                "VoiceOver reads only the kind of control (\"Button\"), so someone who cannot see the screen cannot tell what it does. Voice Control has no name to say either.",
                fix,
            );
            found.detail = element
                .identifier
                .as_ref()
                .map(|i| format!("Identifier: {i}"));
            issues.push(found);
            continue;
        };
        if let Some(reason) = looks_like_code(&label) {
            issues.push(issue(
                Check::Label,
                Severity::Error,
                element,
                format!("Label looks like {reason}"),
                "VoiceOver reads the label out as written, so a name meant for code or an asset catalog (\"icon underscore close\") tells a listener nothing.",
                "Replace the label with words a person would use for the action, and keep code names in the accessibility identifier.",
            ));
            continue;
        }
        if let Some(word) = repeats_role(element, &label) {
            issues.push(issue(
                Check::Label,
                Severity::Warning,
                element,
                format!("Label repeats the element's role (\"{word}\")"),
                "VoiceOver already says what kind of element it is, so a label that includes it is read twice, as in \"Close button, Button\".",
                format!("Drop \"{word}\" from the label; the role is announced from the element's traits."),
            ));
        }
    }
}

/// Why `label` looks like something written for code rather than a person, if it does.
pub fn looks_like_code(label: &str) -> Option<&'static str> {
    let label = label.trim();
    if label.is_empty() || label.chars().any(char::is_whitespace) || label.chars().count() < 2 {
        return None;
    }
    let lower = label.to_lowercase();
    const EXTENSIONS: &[&str] = &[
        ".png", ".jpg", ".jpeg", ".gif", ".svg", ".pdf", ".heic", ".webp", ".tiff",
    ];
    if EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
        return Some("a file name");
    }
    let letters_digits = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric());
    if label.contains('_') && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        let camera = ["img_", "dsc_", "pxl_", "screenshot_"]
            .iter()
            .any(|p| lower.starts_with(p))
            && lower
                .rsplit('_')
                .next()
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
        return Some(if camera {
            "a photo's file name"
        } else {
            "an identifier"
        });
    }
    if is_uuid_or_hex(label) {
        return Some("an identifier");
    }
    // Asset names: "icClose", "ic-close", "btn2", "img3", "iconSettings".
    const PREFIXES: &[&str] = &["icon", "img", "btn", "asset", "ic", "bg", "logo"];
    for prefix in PREFIXES {
        if let Some(rest) = label.strip_prefix(prefix) {
            let next = rest.chars().next();
            if next.is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
                && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                return Some("an asset name");
            }
        }
    }
    // "btn2", "cell14": lower-case letters then digits.
    let letters: String = label.chars().take_while(char::is_ascii_lowercase).collect();
    let rest = &label[letters.len()..];
    if letters.len() >= 2 && !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
        return Some("an identifier");
    }
    // camelCase: "closeButton", but not "iPhone", "eBay" or "watchOS".
    if letters.len() >= 3
        && letters_digits(label)
        && rest.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && !label.ends_with("OS")
    {
        return Some("an identifier");
    }
    // Symbol and bundle names: "chevron.right", "com.example.close"; not "example.com".
    if label.contains('.')
        && label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.')
        && label.split('.').all(|part| !part.is_empty())
        && label.chars().next().is_some_and(|c| c.is_ascii_lowercase())
    {
        const DOMAINS: &[&str] = &[
            "com", "org", "net", "io", "app", "dev", "co", "edu", "gov", "me",
        ];
        let last = label.rsplit('.').next().unwrap_or_default();
        if !DOMAINS.contains(&last) {
            return Some("a symbol name");
        }
    }
    None
}

fn is_uuid_or_hex(label: &str) -> bool {
    let hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
    let parts: Vec<&str> = label.split('-').collect();
    if parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && hex(p))
    {
        return true;
    }
    label.len() >= 12
        && hex(label)
        && label.chars().any(|c| c.is_ascii_digit())
        && label.chars().any(|c| c.is_ascii_alphabetic())
}

/// The role word a label repeats ("Close button" on a button, "Button" alone), if any. A
/// capitalised last word is taken as part of a name, as in Settings' "Action Button" row for the
/// iPhone's Action button.
fn repeats_role(element: &UiElement, label: &str) -> Option<&'static str> {
    let word = roles::role_word(element)?;
    if fold(label.trim()) == word {
        return Some(word);
    }
    let last = label
        .split(|c: char| !c.is_alphanumeric())
        .rfind(|w| !w.is_empty())?;
    (last == word).then_some(word)
}

// MARK: Touch targets

fn check_targets(nodes: &[Node], screen: Rect, issues: &mut Vec<Issue>) {
    let controls: Vec<&Node> = nodes.iter().filter(|n| is_own_control(n)).collect();
    for node in nodes {
        let element = node.element;
        if !matches!(node.kind, Kind::Control | Kind::TextInput)
            || !node.on_screen
            || !element.is_enabled
            || roles::is_key(element)
            || in_status_bar(normalized(element.frame), screen)
        {
            continue;
        }
        let frame = normalized(element.frame);
        let (width, height) = (frame.width, frame.height);
        let short = width < RECOMMENDED_TARGET && height < RECOMMENDED_TARGET;
        // A slider or an index is adjusted by dragging along it (and by swiping up or down with
        // VoiceOver), so its narrow side is not where it is aimed at.
        let thin =
            (width < MINIMUM_TARGET || height < MINIMUM_TARGET) && !roles::is_adjustable(element);
        if !short && !thin {
            continue;
        }
        // A larger control that holds it catches a tap that misses: a button inside a cell, the
        // dictation button inside a search field.
        let holder = node
            .control_above
            .filter(|c| is_larger(c.frame, frame))
            .or_else(|| {
                controls
                    .iter()
                    .map(|c| c.element)
                    .filter(|c| !std::ptr::eq(*c, element) && is_larger(c.frame, frame))
                    .find(|c| contains(c.frame, frame))
            });
        // Its own row repeats it with a larger frame (a switch and the row it sits in).
        if node.control_above.is_some() && holder.is_some() && roles::label(element).is_none() {
            continue;
        }
        let size = format!("{}×{} pt", format::number(width), format::number(height));
        let severity = if holder.is_some() {
            Severity::Notice
        } else if width < MINIMUM_TARGET && height < MINIMUM_TARGET {
            Severity::Error
        } else {
            Severity::Warning
        };
        let title = if short {
            format!("Touch target is {size}, smaller than 44×44 pt")
        } else {
            format!("Touch target is {size}, thinner than 24 pt")
        };
        let mut found = issue(
            Check::TouchTarget,
            severity,
            element,
            title,
            "Small targets are hard to hit for people with limited dexterity or tremor and easy to miss for everyone; Apple's guidelines ask for 44×44 pt and WCAG 2.2 for at least 24×24 pt.",
            "Make the tappable area at least 44×44 pt, for example with padding or a larger content shape, while keeping the visible size if needed.",
        );
        if let Some(holder) = holder {
            found.detail = Some(format!(
                "Inside {}, which is larger; a tap that misses this element lands on that one instead.",
                AuditElement::from(holder).describe()
            ));
        }
        issues.push(found);
    }
}

/// Whether `outer` is a target worth falling back on for `inner`: bigger in both directions, and
/// as big as Apple recommends in at least one.
fn is_larger(outer: Rect, inner: Rect) -> bool {
    let (o, i) = (normalized(outer), normalized(inner));
    o.width >= i.width
        && o.height >= i.height
        && o.width * o.height > i.width * i.height
        && o.width.max(o.height) >= RECOMMENDED_TARGET
}

// MARK: Images and decoration

/// Labels that describe how something looks rather than what it means.
const DECORATIVE_WORDS: &[&str] = &[
    "image",
    "icon",
    "picture",
    "photo",
    "graphic",
    "divider",
    "separator",
    "background",
    "spacer",
    "line",
    "decoration",
    "decorative",
    "shadow",
    "border",
];

fn check_images(nodes: &[Node], issues: &mut Vec<Issue>) {
    for node in nodes {
        let element = node.element;
        if !node.visible || node.control_above.is_some() {
            continue;
        }
        let frame = normalized(element.frame);
        match node.kind {
            Kind::Image => {
                let label = roles::own_label(element);
                if frame.width <= 2.0 || frame.height <= 2.0 {
                    issues.push(issue(
                        Check::Image,
                        Severity::Notice,
                        element,
                        "Decorative line is exposed to VoiceOver",
                        "VoiceOver stops on it and has nothing useful to say, which costs a swipe each time.",
                        "Hide it from accessibility (accessibilityHidden, or a decorative Image in SwiftUI).",
                    ));
                } else if let Some(label) = label {
                    if let Some(reason) = looks_like_code(label) {
                        issues.push(issue(
                            Check::Image,
                            Severity::Warning,
                            element,
                            format!("Image label looks like {reason}"),
                            "VoiceOver reads it out as written, which says nothing about the picture.",
                            "Describe what the picture shows or means, or hide it from accessibility if it only decorates.",
                        ));
                    } else if is_decorative_label(label) {
                        issues.push(issue(
                            Check::Image,
                            Severity::Notice,
                            element,
                            "Image is labelled only as what it is",
                            "A label like \"image\" or \"divider\" adds a stop without information; VoiceOver already says \"Image\".",
                            "If the image carries meaning, describe it; if it decorates, hide it from accessibility.",
                        ));
                    } else if let Some(word) = repeats_role(element, label) {
                        issues.push(issue(
                            Check::Image,
                            Severity::Notice,
                            element,
                            format!("Image label repeats the role (\"{word}\")"),
                            "VoiceOver says \"Image\" after the label, so the word is heard twice.",
                            format!("Drop \"{word}\" from the label."),
                        ));
                    }
                } else if roles::value(element).is_none() {
                    issues.push(issue(
                        Check::Image,
                        Severity::Warning,
                        element,
                        "Image without a label is exposed to VoiceOver",
                        "VoiceOver stops on it and says only \"Image\" (or reads its file name), so a listener cannot tell whether it matters.",
                        "Give it a label that says what it shows, or hide it from accessibility if it is decoration.",
                    ));
                }
            }
            // Something VoiceOver lands on that has nothing to say: an empty view made
            // accessible, a spacer with a trait.
            Kind::Other
                if node.on_screen
                    && element.children.is_empty()
                    && !roles::says_something(element) =>
            {
                issues.push(issue(
                    Check::Image,
                    Severity::Notice,
                    element,
                    "Element with nothing to read is exposed to VoiceOver",
                    "VoiceOver stops on it and says nothing useful, so a listener wastes a swipe and wonders what they missed.",
                    "Give it a label if it means something; otherwise hide it from accessibility.",
                ));
            }
            _ => {}
        }
    }
}

fn is_decorative_label(label: &str) -> bool {
    let folded = fold(label);
    let words: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    !words.is_empty() && words.len() <= 2 && words.iter().all(|w| DECORATIVE_WORDS.contains(w))
}

// MARK: Duplicate labels

/// What makes two controls read the same: folded label, folded value, and whether each is a
/// text field.
type ReadAs = (String, String, bool);

fn check_duplicates(nodes: &[Node], issues: &mut Vec<Issue>) {
    let mut groups: Vec<(ReadAs, Vec<&UiElement>)> = Vec::new();
    for node in nodes.iter().filter(|n| is_own_control(n) && n.on_screen) {
        let Some(label) = roles::label(node.element) else {
            continue;
        };
        let key = (
            fold(&label),
            roles::value(node.element).map(fold).unwrap_or_default(),
            node.kind == Kind::TextInput,
        );
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(node.element),
            None => groups.push((key, vec![node.element])),
        }
    }
    for (_, members) in groups {
        // One control reported twice (a row and the switch in it) is not two controls.
        let mut distinct: Vec<&UiElement> = Vec::new();
        for element in members {
            let same = distinct.iter().any(|kept| {
                let (a, b) = (normalized(kept.frame), normalized(element.frame));
                let smaller = (a.width * a.height).min(b.width * b.height);
                contains(a, b) || contains(b, a) || overlap(a, b) > smaller * 0.5
            });
            if !same {
                distinct.push(element);
            }
        }
        if distinct.len() < 2 {
            continue;
        }
        let label = roles::label(distinct[0]).unwrap_or_default();
        let mut found = issue(
            Check::DuplicateLabel,
            Severity::Warning,
            distinct[0],
            format!(
                "{} controls are all called {}",
                distinct.len(),
                format::q(&label)
            ),
            "Someone moving through the screen with VoiceOver, or asking Voice Control to tap a name, cannot tell these apart.",
            "Make each label say what is different, such as \"Delete Photo\" and \"Delete Album\", or add the item's name (\"Edit, Home address\").",
        );
        found.elements = distinct.into_iter().map(AuditElement::from).collect();
        issues.push(found);
    }
}

// MARK: Contrast

/// The status bar's height on an iPhone with a Dynamic Island, in points.
const STATUS_BAR_HEIGHT: f64 = 54.0;

/// Whether `frame` sits in the status bar, which the system draws over the app (and over the
/// wallpaper on the home screen), so the app cannot change its contrast or the size of what is
/// in it, such as the "Return to …" link to the previous app.
fn in_status_bar(frame: Rect, screen: Rect) -> bool {
    screen.height > screen.width && frame.y + frame.height <= STATUS_BAR_HEIGHT
}

/// Text shorter than this is not reliably measured; taller frames are not lines of text.
const MIN_TEXT_FRAME: f64 = 10.0;
const MAX_TEXT_FRAME: f64 = 300.0;

fn check_contrast(nodes: &[Node], screen: Screen<'_>, report: &mut AuditReport) {
    let screen_frame = Rect::new(
        0.0,
        0.0,
        f64::from(screen.pixels.width) / screen.scale,
        f64::from(screen.pixels.height) / screen.scale,
    );
    let mut unreadable = 0;
    for node in nodes {
        let element = node.element;
        let frame = normalized(element.frame);
        let candidate = matches!(node.kind, Kind::Text | Kind::Control)
            && node.on_screen
            && element.is_enabled
            && !roles::is_key(element)
            // A switch's or slider's frame is its track, not text.
            && !roles::is_switch(element)
            && !roles::is_adjustable(element)
            && !in_status_bar(frame, screen_frame)
            && roles::own_label(element).is_some()
            && !node.holds_text
            && (MIN_TEXT_FRAME..=MAX_TEXT_FRAME).contains(&frame.height);
        if !candidate {
            continue;
        }
        let estimate = match contrast::estimate(screen.pixels, frame, screen.scale) {
            Ok(estimate) => estimate,
            Err(NoEstimate::BusyBackground) => {
                unreadable += 1;
                continue;
            }
            Err(_) => continue,
        };
        report.contrast_checked += 1;
        let minimum = estimate.minimum();
        if estimate.ratio >= minimum {
            continue;
        }
        let severity = if estimate.ratio < contrast::LARGE_TEXT_MINIMUM {
            Severity::Error
        } else {
            Severity::Warning
        };
        let hex = |c: [u8; 3]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        let size = estimate
            .font_size()
            .map(|s| format!(", text about {} pt", format::number(s)))
            .unwrap_or_default();
        let mut found = issue(
            Check::Contrast,
            severity,
            element,
            format!(
                "Text contrast is about {:.1}:1, below {}:1",
                estimate.ratio,
                format::number(minimum)
            ),
            "Low-contrast text is hard to read for people with low vision or colour blindness, and for anyone in bright light. WCAG AA asks for 4.5:1, or 3:1 for large text.",
            "Darken the text or lighten its background (or the reverse in Dark Mode); system colours such as label and secondaryLabel adapt for you. Check again with Increase Contrast on.",
        );
        found.detail = Some(format!(
            "Estimated from the screenshot: {} on {}{size}",
            hex(estimate.foreground),
            hex(estimate.background)
        ));
        found.estimated = true;
        report.issues.push(found);
    }
    if unreadable > 0 {
        report.notes.push(format!(
            "Contrast could not be estimated for {unreadable} text element{} drawn over an image, gradient or blur.",
            if unreadable == 1 { "" } else { "s" }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::contrast::tests::{canvas, fill, text};

    fn screen(children: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .label("Fixture")
            .children(children)
    }

    fn button(label: &str, frame: Rect) -> UiElement {
        UiElement::new("Button", frame).label(label)
    }

    fn found(root: &UiElement) -> Vec<(Check, Severity, String)> {
        audit(root, None)
            .issues
            .into_iter()
            .map(|i| (i.check, i.severity, i.title))
            .collect()
    }

    fn checks(root: &UiElement, check: Check) -> Vec<Issue> {
        audit(root, None)
            .issues
            .into_iter()
            .filter(|i| i.check == check)
            .collect()
    }

    #[test]
    fn a_control_without_a_label_is_an_error() {
        let root = screen(vec![
            UiElement::new("Button", Rect::new(16.0, 100.0, 44.0, 44.0)).identifier("closeButton"),
        ]);
        let issues = checks(&root, Check::Label);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].severity, Severity::Error);
        assert_eq!(issues[0].title, "Control without a label");
        assert_eq!(issues[0].detail.as_deref(), Some("Identifier: closeButton"));
    }

    #[test]
    fn labels_that_are_fine_are_not_flagged() {
        let root = screen(vec![
            // The text inside names the button.
            UiElement::new("Button", Rect::new(16.0, 100.0, 200.0, 44.0)).children(vec![
                UiElement::new("StaticText", Rect::new(20.0, 110.0, 60.0, 20.0)).label("Continue"),
            ]),
            // The placeholder names the field.
            UiElement::new("TextField", Rect::new(16.0, 160.0, 300.0, 44.0))
                .value("Search")
                .traits(&["searchField"]),
            button("Wi-Fi", Rect::new(16.0, 220.0, 300.0, 44.0)),
            button("iPhone Storage", Rect::new(16.0, 270.0, 300.0, 44.0)),
            button("watchOS", Rect::new(16.0, 320.0, 300.0, 44.0)),
            button("apple.com", Rect::new(16.0, 370.0, 300.0, 44.0)),
            button("eBay", Rect::new(16.0, 420.0, 300.0, 44.0)),
            button("4G", Rect::new(16.0, 470.0, 300.0, 44.0)),
            // Keys are Apple's.
            UiElement::new("Key", Rect::new(0.0, 700.0, 30.0, 40.0)),
        ]);
        assert_eq!(found(&root), []);
    }

    #[test]
    fn code_like_labels_are_named_for_what_they_look_like() {
        for (label, reason) in [
            ("icon_close", "an identifier"),
            ("IMG_0012", "a photo's file name"),
            ("btn2", "an asset name"),
            ("cell14", "an identifier"),
            ("icClose", "an asset name"),
            ("ic-close", "an asset name"),
            ("closeButton", "an identifier"),
            ("chevron.right", "a symbol name"),
            ("photo.png", "a file name"),
            ("3F2504E0-4F89-11D3-9A0C-0305E82C3301", "an identifier"),
        ] {
            assert_eq!(looks_like_code(label), Some(reason), "{label}");
        }
        for label in [
            "Close",
            "iPhone",
            "iCloud Drive",
            "macOS",
            "tvOS",
            "Wi-Fi",
            "apple.com",
            "OK",
            "4G",
            "AirDrop",
            "mp",
            "Face ID & Passcode",
        ] {
            assert_eq!(looks_like_code(label), None, "{label}");
        }
    }

    #[test]
    fn a_label_that_repeats_the_role_is_a_warning() {
        let root = screen(vec![
            button("Close button", Rect::new(16.0, 100.0, 44.0, 44.0)),
            button("Button", Rect::new(16.0, 150.0, 44.0, 44.0)),
            // "Buttons" is a word in its own right; a capitalised "Button" names a thing.
            button("Show Buttons", Rect::new(16.0, 200.0, 200.0, 44.0)),
            button("Action Button", Rect::new(16.0, 300.0, 200.0, 44.0)),
            UiElement::new("StaticText", Rect::new(16.0, 260.0, 200.0, 20.0)).label("Back button"),
        ]);
        let titles: Vec<String> = checks(&root, Check::Label)
            .into_iter()
            .map(|i| i.title)
            .collect();
        assert_eq!(
            titles,
            [
                "Label repeats the element's role (\"button\")",
                "Label repeats the element's role (\"button\")"
            ]
        );
    }

    #[test]
    fn small_targets_are_graded_by_size() {
        let root = screen(vec![
            button("Small", Rect::new(16.0, 100.0, 30.0, 30.0)),
            button("Tiny", Rect::new(16.0, 150.0, 20.0, 20.0)),
            button("Thin", Rect::new(16.0, 200.0, 200.0, 20.0)),
            button("Fine", Rect::new(16.0, 250.0, 44.0, 44.0)),
            button("Wide enough", Rect::new(16.0, 300.0, 60.0, 30.0)),
            button("Disabled", Rect::new(16.0, 350.0, 20.0, 20.0)).disabled(),
            button("Off screen", Rect::new(390.0, 400.0, 30.0, 30.0)),
            // Contacts' section index.
            UiElement::new("Slider", Rect::new(387.0, 116.0, 15.0, 672.0)).label("Section index"),
            // The system's link back to the previous app, in the status bar.
            button("Return to Mail", Rect::new(12.0, 33.0, 107.7, 13.3)),
        ]);
        let issues: Vec<(Severity, String)> = checks(&root, Check::TouchTarget)
            .into_iter()
            .map(|i| (i.severity, i.elements[0].label.clone().unwrap()))
            .collect();
        assert_eq!(
            issues,
            [
                (Severity::Error, "Tiny".to_owned()),
                (Severity::Warning, "Small".to_owned()),
                (Severity::Warning, "Thin".to_owned()),
            ]
        );
    }

    #[test]
    fn a_small_control_inside_a_large_one_is_only_a_notice() {
        let root = screen(vec![
            UiElement::new("TextField", Rect::new(33.0, 803.0, 336.0, 38.0))
                .value("Search")
                .traits(&["searchField"]),
            button("Dictate", Rect::new(336.0, 811.0, 17.0, 22.0)),
            UiElement::new("Cell", Rect::new(0.0, 100.0, 402.0, 60.0))
                .label("Song")
                .children(vec![button("More", Rect::new(360.0, 115.0, 30.0, 30.0))]),
        ]);
        let issues = checks(&root, Check::TouchTarget);
        // The search field is under 44 pt tall but wide enough, and is not flagged itself.
        assert_eq!(issues.len(), 2);
        let more = issues
            .iter()
            .find(|i| i.elements[0].label.as_deref() == Some("More"))
            .unwrap();
        assert_eq!(more.severity, Severity::Notice);
        assert!(
            more.detail
                .as_deref()
                .unwrap()
                .starts_with("Inside Cell \"Song\"")
        );
        let dictate = issues
            .iter()
            .find(|i| i.elements[0].label.as_deref() == Some("Dictate"))
            .unwrap();
        assert_eq!(dictate.severity, Severity::Notice);
        assert!(
            dictate
                .detail
                .as_deref()
                .unwrap()
                .starts_with("Inside TextField")
        );
    }

    #[test]
    fn images_and_decoration() {
        let root = screen(vec![
            UiElement::new("Image", Rect::new(16.0, 100.0, 60.0, 60.0)),
            UiElement::new("Image", Rect::new(16.0, 170.0, 60.0, 60.0)).label("IMG_0012"),
            UiElement::new("Image", Rect::new(16.0, 240.0, 370.0, 1.0)).label("Divider"),
            UiElement::new("Image", Rect::new(16.0, 250.0, 60.0, 60.0)).label("icon"),
            UiElement::new("Image", Rect::new(16.0, 320.0, 60.0, 60.0)).label("Profile image"),
            UiElement::new("GenericElement", Rect::new(16.0, 400.0, 60.0, 60.0)),
            // Fine: described, part of a control, or a status bar item with a label.
            UiElement::new("Image", Rect::new(16.0, 470.0, 60.0, 60.0))
                .label("Golden Gate Bridge at dusk"),
            button("Share", Rect::new(16.0, 540.0, 44.0, 44.0)).children(vec![UiElement::new(
                "Image",
                Rect::new(26.0, 550.0, 24.0, 24.0),
            )]),
            UiElement::new("GenericElement", Rect::new(339.0, 26.0, 27.0, 13.0))
                .label("100% battery power"),
        ]);
        let titles: Vec<(Severity, String)> = checks(&root, Check::Image)
            .into_iter()
            .map(|i| (i.severity, i.title))
            .collect();
        assert_eq!(
            titles,
            [
                (
                    Severity::Warning,
                    "Image without a label is exposed to VoiceOver".to_owned()
                ),
                (
                    Severity::Warning,
                    "Image label looks like a photo's file name".to_owned()
                ),
                (
                    Severity::Notice,
                    "Decorative line is exposed to VoiceOver".to_owned()
                ),
                (
                    Severity::Notice,
                    "Image is labelled only as what it is".to_owned()
                ),
                (
                    Severity::Notice,
                    "Image label repeats the role (\"image\")".to_owned()
                ),
                (
                    Severity::Notice,
                    "Element with nothing to read is exposed to VoiceOver".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn duplicate_labels_are_one_issue_per_group() {
        let root = screen(vec![
            button("Delete", Rect::new(16.0, 100.0, 80.0, 44.0)),
            button("Delete", Rect::new(16.0, 200.0, 80.0, 44.0)),
            button("delete", Rect::new(16.0, 300.0, 80.0, 44.0)),
            // A switch reported as its row and as its control.
            UiElement::new("CheckBox", Rect::new(20.0, 400.0, 362.0, 54.0))
                .label("Bold Text")
                .value("0")
                .traits(&["switch"]),
            UiElement::new("CheckBox", Rect::new(299.0, 413.0, 63.0, 28.0))
                .label("Bold Text")
                .value("0")
                .traits(&["switch"]),
            // Told apart by their values, as the home screen's app and widget are.
            button("Calendar", Rect::new(16.0, 500.0, 80.0, 80.0)),
            button("Calendar", Rect::new(116.0, 500.0, 160.0, 80.0)).value("Widget"),
        ]);
        let issues = checks(&root, Check::DuplicateLabel);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].title, "3 controls are all called \"Delete\"");
        assert_eq!(issues[0].elements.len(), 3);
    }

    #[test]
    fn low_contrast_text_is_found_from_pixels() {
        // Two pixels per point; each label's frame is 120×20 pt at x 16.
        let mut pixels = canvas(402 * 2, 300 * 2, [255, 255, 255]);
        // #999999 on white, 2.85:1.
        text(&mut pixels, 36, 206, 230, 24, [0x99, 0x99, 0x99]);
        // #767676 on white, 4.54:1.
        text(&mut pixels, 36, 306, 230, 24, [0x76, 0x76, 0x76]);
        // On a photo-like background: no estimate.
        for y in 400..440u32 {
            for x in 32..272u32 {
                fill(
                    &mut pixels,
                    x,
                    y,
                    1,
                    1,
                    [
                        (x * 7 % 256) as u8,
                        (y * 11 % 256) as u8,
                        ((x + y) * 5 % 256) as u8,
                    ],
                );
            }
        }
        let root = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 300.0)).children(vec![
            UiElement::new("StaticText", Rect::new(16.0, 100.0, 120.0, 20.0)).label("Faint"),
            UiElement::new("StaticText", Rect::new(16.0, 150.0, 120.0, 20.0)).label("Just enough"),
            UiElement::new("StaticText", Rect::new(16.0, 200.0, 120.0, 20.0)).label("Busy"),
            // Disabled text is exempt; a field's placeholder is not checked.
            UiElement::new("StaticText", Rect::new(16.0, 100.0, 120.0, 20.0))
                .label("Off")
                .disabled(),
            UiElement::new("TextField", Rect::new(16.0, 100.0, 120.0, 20.0)).value("Email"),
            // A switch's frame holds its track.
            UiElement::new("CheckBox", Rect::new(16.0, 100.0, 120.0, 20.0))
                .label("Bold Text")
                .traits(&["switch"]),
        ]);
        let report = audit(
            &root,
            Some(Screen {
                pixels: &pixels,
                scale: 2.0,
            }),
        );
        let issues: Vec<&Issue> = report
            .issues
            .iter()
            .filter(|i| i.check == Check::Contrast)
            .collect();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].elements[0].label.as_deref(), Some("Faint"));
        assert_eq!(issues[0].severity, Severity::Error);
        assert!(issues[0].estimated);
        assert!(
            issues[0].title.starts_with("Text contrast is about 2."),
            "{}",
            issues[0].title
        );
        assert!(
            issues[0].title.ends_with("below 4.5:1"),
            "{}",
            issues[0].title
        );
        assert!(issues[0].detail.as_deref().unwrap().contains("on #FFFFFF"));
        assert_eq!(report.contrast_checked, 2);
        assert_eq!(report.notes.len(), 1, "{:?}", report.notes);
    }

    #[test]
    fn the_status_bar_is_left_to_the_system() {
        let portrait = Rect::new(0.0, 0.0, 402.0, 874.0);
        assert!(in_status_bar(Rect::new(57.0, 22.0, 35.0, 20.0), portrait));
        assert!(!in_status_bar(Rect::new(16.0, 62.0, 80.0, 44.0), portrait));
        assert!(!in_status_bar(
            Rect::new(57.0, 22.0, 35.0, 20.0),
            Rect::new(0.0, 0.0, 874.0, 402.0)
        ));
    }

    #[test]
    fn a_report_reads_in_order_and_can_be_narrowed() {
        let root = screen(vec![
            button("Small", Rect::new(16.0, 600.0, 30.0, 30.0)),
            UiElement::new("Button", Rect::new(16.0, 100.0, 44.0, 44.0)),
            button("Close button", Rect::new(200.0, 300.0, 44.0, 44.0)),
        ]);
        let mut report = audit(&root, None);
        let ids: Vec<&str> = report.issues.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["label-1", "label-2", "touch-target-1"]);
        let text = report.text();
        assert!(
            text.starts_with(
                "Accessibility audit: 1 error, 2 warnings, no notices among 3 elements on screen."
            ),
            "{text}"
        );
        assert!(
            text.contains("- [label-1] Control without a label: Button (16,100 44×44)"),
            "{text}"
        );

        report
            .restrict(
                &Scope {
                    area: Some(Rect::new(0.0, 500.0, 402.0, 200.0)),
                    element: None,
                },
                &root,
            )
            .unwrap();
        assert_eq!(report.issues.len(), 1);

        let mut report = audit(&root, None);
        report
            .restrict(
                &Scope {
                    area: None,
                    element: Some(ElementQuery::Label("Close button".into())),
                },
                &root,
            )
            .unwrap();
        assert_eq!(report.issues.len(), 1);
        assert!(
            report
                .restrict(
                    &Scope {
                        area: None,
                        element: Some(ElementQuery::Label("Nowhere".into()))
                    },
                    &root
                )
                .is_err()
        );
    }
}
