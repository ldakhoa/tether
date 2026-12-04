//! What changes on a screen at the largest accessibility text size, from the accessibility tree
//! read before and after the size changed.
//!
//! The tree shows where text and controls are, not how text is drawn, so this finds layout that
//! breaks rather than every truncated line: text that runs past the screen's sides, controls
//! pushed off it, elements that came to overlap, and a screen whose text does not grow at all.
//! A label that is cut short with "…" inside its frame looks the same in the tree as one that
//! fits, so truncation within a frame is not reported. Content that moves below the bottom edge
//! is not a problem in itself, since it can be scrolled to.

use super::audit::{AuditElement, Check, Issue, Severity};
use super::roles::{self, Kind};
use super::voiceover::{contains, has_area, intersects, normalized, overlap};
use crate::model::{Rect, UiElement};
use crate::ui::fold;

/// A frame that grew by this much counts as text that responds to the size setting.
const GROWTH: f64 = 1.2;
/// Elements that share more than this share of the smaller one's area overlap.
const OVERLAP_SHARE: f64 = 0.2;

/// Compares the screen at its normal text size (`before`) with the same screen at the largest
/// size (`after`). The frames in the issues are where the elements are at the largest size.
pub fn compare(before: &UiElement, after: &UiElement) -> Vec<Issue> {
    let screen = normalized(after.frame);
    let before_items = items(before);
    let after_items = items(after);
    let mut issues = Vec::new();

    // Off the sides of the screen.
    for item in &after_items {
        let frame = normalized(item.element.frame);
        let off = frame.x < screen.x - 0.5 || frame.x + frame.width > screen.x + screen.width + 0.5;
        if !off || !has_area(frame) {
            continue;
        }
        let earlier = matching(&before_items, item);
        // It was already off the side (a carousel scrolled sideways): not caused by the size.
        if earlier.is_some_and(|e| !within_sides(e.element.frame, normalized(before.frame))) {
            continue;
        }
        let (title, why, fix) = if item.kind == Kind::Text {
            (
                "Text runs past the side of the screen at the largest text size",
                "People who need large text cannot read the part that is cut off.",
                "Let the text wrap onto more lines (no fixed line count, no fixed height), or switch to a vertical layout at accessibility sizes.",
            )
        } else {
            (
                "Control is pushed off the screen at the largest text size",
                "People who need large text cannot see or reach it.",
                "Let rows wrap or stack vertically at accessibility text sizes (for example, a ViewThatFits or a layout that checks dynamicTypeSize.isAccessibilitySize).",
            )
        };
        issues.push(large_issue(
            item.element,
            Severity::Warning,
            title,
            why,
            fix,
        ));
    }

    // Overlaps that the larger text caused.
    for (i, a) in after_items.iter().enumerate() {
        for b in &after_items[i + 1..] {
            if contains(a.element.frame, b.element.frame)
                || contains(b.element.frame, a.element.frame)
            {
                continue;
            }
            if !overlaps(a.element.frame, b.element.frame) {
                continue;
            }
            let was = matching(&before_items, a).zip(matching(&before_items, b));
            // Overlapping already at the normal size is a design choice (a badge on an icon).
            if was.is_some_and(|(x, y)| overlaps(x.element.frame, y.element.frame)) {
                continue;
            }
            let mut issue = large_issue(
                a.element,
                Severity::Warning,
                "Elements overlap at the largest text size",
                "Overlapping text is hard or impossible to read, and a tap may land on the wrong control.",
                "Give the elements room to grow: avoid fixed heights and absolute positions, and let rows stack vertically at accessibility sizes.",
            );
            issue.elements.push(AuditElement::from(b.element));
            issues.push(issue);
        }
    }

    // A screen whose text did not grow at all.
    let mut compared = 0;
    let mut grew = 0;
    let mut stayed: Vec<&UiElement> = Vec::new();
    for item in before_items.iter().filter(|i| i.kind == Kind::Text) {
        let Some(later) = matching(&after_items, item) else {
            continue;
        };
        compared += 1;
        let (h0, h1) = (
            normalized(item.element.frame).height,
            normalized(later.element.frame).height,
        );
        if h0 > 0.0 && h1 / h0 >= GROWTH {
            grew += 1;
        } else {
            stayed.push(later.element);
        }
    }
    if compared >= 3 && grew == 0 {
        let mut issue = large_issue(
            stayed[0],
            Severity::Warning,
            "Text does not grow with the text size setting",
            "People who set a larger text size need it to read at all; text drawn at a fixed size stays too small for them.",
            "Use text styles (.body, .headline, UIFont.preferredFont(forTextStyle:)) or scale custom fonts with UIFontMetrics or SwiftUI's relativeTo, and set adjustsFontForContentSizeCategory on UIKit labels.",
        );
        issue.elements = stayed
            .iter()
            .take(5)
            .map(|e| AuditElement::from(e))
            .collect();
        issue.detail = Some(format!(
            "None of the {compared} text elements found at both sizes grew."
        ));
        issues.push(issue);
    }
    issues
}

fn large_issue(
    element: &UiElement,
    severity: Severity,
    title: &str,
    why: &str,
    fix: &str,
) -> Issue {
    Issue {
        id: String::new(),
        check: Check::LargeText,
        severity,
        elements: vec![AuditElement::from(element)],
        title: title.to_owned(),
        why: why.to_owned(),
        fix: fix.to_owned(),
        detail: Some("Frames are where the elements were at the largest text size.".to_owned()),
        estimated: false,
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    let (a, b) = (normalized(a), normalized(b));
    let smaller = (a.width * a.height).min(b.width * b.height);
    smaller > 0.0 && overlap(a, b) > smaller * OVERLAP_SHARE
}

fn within_sides(frame: Rect, screen: Rect) -> bool {
    let frame = normalized(frame);
    frame.x >= screen.x - 0.5 && frame.x + frame.width <= screen.x + screen.width + 0.5
}

/// A labelled element VoiceOver would stop on, with what identifies it across the two reads.
struct Item<'a> {
    element: &'a UiElement,
    kind: Kind,
    key: (String, String),
}

/// Text and controls that are partly on screen (vertically, at least), outermost controls only.
fn items(root: &UiElement) -> Vec<Item<'_>> {
    fn visit<'a>(element: &'a UiElement, screen: Rect, out: &mut Vec<Item<'a>>) {
        let kind = roles::kind(element);
        let control = matches!(kind, Kind::Control | Kind::TextInput);
        if (control || kind == Kind::Text) && !roles::is_key(element) {
            let frame = normalized(element.frame);
            let vertical = Rect::new(
                frame.x.max(screen.x).min(screen.x + screen.width - 1.0),
                frame.y,
                1.0,
                frame.height,
            );
            if let Some(label) = roles::label(element)
                && has_area(frame)
                && intersects(vertical, screen)
            {
                out.push(Item {
                    element,
                    kind,
                    key: (element.role.clone(), fold(&label)),
                });
            }
            if control {
                return;
            }
        }
        for child in &element.children {
            visit(child, screen, out);
        }
    }
    let screen = normalized(root.frame);
    let mut out = Vec::new();
    for child in &root.children {
        visit(child, screen, &mut out);
    }
    out
}

/// The element in `items` that is `item` at the other size: the same role and label, and of
/// several such, the one nearest to where `item` is.
fn matching<'a, 'b>(items: &'b [Item<'a>], item: &Item<'_>) -> Option<&'b Item<'a>> {
    let here = normalized(item.element.frame);
    let distance = |other: &Item<'_>| {
        let there = normalized(other.element.frame);
        (there.y - here.y).abs() + (there.x - here.x).abs()
    };
    items
        .iter()
        .filter(|i| i.key == item.key)
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(children: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
    }

    fn text(label: &str, frame: Rect) -> UiElement {
        UiElement::new("StaticText", frame).label(label)
    }

    fn titles(issues: &[Issue]) -> Vec<&str> {
        issues.iter().map(|i| i.title.as_str()).collect()
    }

    #[test]
    fn text_that_wraps_and_grows_is_fine() {
        let before = screen(vec![
            text("Title", Rect::new(16.0, 100.0, 200.0, 34.0)),
            text("Body", Rect::new(16.0, 140.0, 370.0, 22.0)),
            text("Footer", Rect::new(16.0, 170.0, 370.0, 18.0)),
            UiElement::new("Button", Rect::new(16.0, 200.0, 370.0, 44.0)).label("Continue"),
        ]);
        let after = screen(vec![
            text("Title", Rect::new(16.0, 100.0, 370.0, 120.0)),
            text("Body", Rect::new(16.0, 230.0, 370.0, 180.0)),
            text("Footer", Rect::new(16.0, 420.0, 370.0, 120.0)),
            // Moved below the bottom edge: it can be scrolled to.
            UiElement::new("Button", Rect::new(16.0, 900.0, 370.0, 80.0)).label("Continue"),
        ]);
        assert_eq!(titles(&compare(&before, &after)), Vec::<&str>::new());
    }

    #[test]
    fn finds_text_past_the_side_controls_pushed_off_and_new_overlaps() {
        let before = screen(vec![
            text("Long title", Rect::new(16.0, 100.0, 300.0, 34.0)),
            text("Name", Rect::new(16.0, 200.0, 100.0, 22.0)),
            UiElement::new("Button", Rect::new(300.0, 190.0, 80.0, 44.0)).label("Edit"),
            text("Price", Rect::new(16.0, 300.0, 100.0, 22.0)),
            text("Badge", Rect::new(80.0, 296.0, 30.0, 30.0)),
        ]);
        let after = screen(vec![
            text("Long title", Rect::new(16.0, 100.0, 520.0, 120.0)),
            text("Name", Rect::new(16.0, 240.0, 300.0, 80.0)),
            UiElement::new("Button", Rect::new(330.0, 250.0, 140.0, 60.0)).label("Edit"),
            // Overlapped before too: not reported.
            text("Price", Rect::new(16.0, 340.0, 200.0, 80.0)),
            text("Badge", Rect::new(180.0, 330.0, 60.0, 60.0)),
            // Overlaps "Name" only at the large size.
            text("Subtitle", Rect::new(16.0, 280.0, 300.0, 60.0)),
        ]);
        let issues = compare(&before, &after);
        assert_eq!(
            titles(&issues),
            [
                "Text runs past the side of the screen at the largest text size",
                "Control is pushed off the screen at the largest text size",
                "Elements overlap at the largest text size",
            ]
        );
        let overlap = &issues[2];
        let labels: Vec<_> = overlap
            .elements
            .iter()
            .map(|e| e.label.clone().unwrap())
            .collect();
        assert_eq!(labels, ["Name", "Subtitle"]);
    }

    #[test]
    fn a_screen_whose_text_stays_the_same_size_is_reported_once() {
        let before = screen(vec![
            text("One", Rect::new(16.0, 100.0, 200.0, 20.0)),
            text("Two", Rect::new(16.0, 130.0, 200.0, 20.0)),
            text("Three", Rect::new(16.0, 160.0, 200.0, 20.0)),
        ]);
        let issues = compare(&before, &before.clone());
        assert_eq!(
            titles(&issues),
            ["Text does not grow with the text size setting"]
        );
        assert_eq!(issues[0].elements.len(), 3);
        assert_eq!(
            issues[0].detail.as_deref(),
            Some("None of the 3 text elements found at both sizes grew.")
        );
    }
}
