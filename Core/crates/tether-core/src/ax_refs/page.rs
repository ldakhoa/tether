//! Whether an action left the device on the page it acted on. `run_steps` runs a list of
//! commands written against one screen; once the screen is a different page, the rest of the
//! list no longer applies, even where the new page has an element of the same name.

use std::collections::HashSet;

use super::{Name, Node, Nodes};
use crate::model::UiElement;

/// A screen for [`page_change`]: its tree and, when the on-screen keyboard is up, where the
/// keyboard begins, in points from the top. A tree does not always put the keys under an
/// element of their own, so the caller says where they are; everything from there down is the
/// keyboard's and says nothing about the page.
#[derive(Clone, Copy)]
pub(crate) struct Page<'a> {
    pub(crate) tree: &'a UiElement,
    pub(crate) keyboard_top: Option<f64>,
}

impl<'a> From<&'a UiElement> for Page<'a> {
    fn from(tree: &'a UiElement) -> Self {
        Self {
            tree,
            keyboard_top: None,
        }
    }
}

/// Why `after` is no longer the page `before` showed, or `None` when it still is. `scrolled`
/// says the action was a scroll, which moves content inside scroll containers on purpose.
///
/// The rule uses only what every platform's element tree gives (an app at the root, roles,
/// labels, identifiers, frames and the scroll containers), and on doubt it calls the page
/// changed. `after` is a different page when any of these holds:
///
/// 1. **Another app**: both roots name their app and the names differ: the identifiers when
///    both have one, otherwise the labels. A root that names nothing says nothing: a read that
///    could not ask the device which app is in front still lists the screen's elements, and
///    the rules below judge those.
/// 2. **Another title**: the named headings on screen outside every scroll container (a
///    navigation bar's title, a screen's heading) are not the same set. A title that appears
///    where there was none, or disappears, counts.
/// 3. **The old page is mostly gone**: fewer than three in four of `before`'s anchors are still
///    on screen in `after`.
/// 4. **The screen is mostly new**: fewer than half of `after`'s anchors were on `before`.
///
/// An *anchor* is an element on screen that has an identifier or a name (role and label, or
/// value) no other element in its tree shares, outside the on-screen keyboard (an element with
/// that role, or everything from [`Page::keyboard_top`] down) and other than
/// the system clock and the titles rule 2 has already compared; for a scroll, only the anchors
/// outside every scroll container count. An anchor is *still there* when the pairing that keeps
/// refs across reads pairs it with an element on screen in the other tree, or when the other
/// tree shows the same element in the same place: the pairing wants a neighbor that stayed as
/// well, which the only named element beside a list does not have. Rules 3 and 4 say nothing
/// about a tree with no anchors.
///
/// So a switch that flips, a field that fills, a label that changes, a keyboard that comes or
/// goes, or a few rows that appear keep the page; a push to a screen with another title, a
/// sheet with its own title, a screen whose controls were replaced, or one that a covering
/// view mostly fills is a different page.
pub(crate) fn page_change<'a>(
    before: impl Into<Page<'a>>,
    after: impl Into<Page<'a>>,
    scrolled: bool,
) -> Option<String> {
    let (before, after) = (before.into(), after.into());
    if before.tree == after.tree {
        return None;
    }
    let old = Nodes::new(before.tree);
    let new = Nodes::new(after.tree);
    if another_app(old.app, new.app) {
        return Some("a different app is in front".into());
    }
    let titles = old.titles();
    let new_titles = new.titles();
    if titles != new_titles {
        return Some(format!(
            "the screen's title changed from {} to {}",
            title_list(&titles),
            title_list(&new_titles)
        ));
    }
    let pairs = old.pair_with(&new);
    let anchors = old.anchors(scrolled, before.keyboard_top);
    let kept = anchors
        .iter()
        .filter(|&&index| {
            pairs[index].is_some_and(|paired| !new.items[paired].offscreen)
                || new.shows_in_place(&old.items[index])
        })
        .count();
    if kept * 4 < anchors.len() * 3 {
        return Some(format!(
            "{} of the {} elements it identified by name are no longer on screen",
            anchors.len() - kept,
            anchors.len()
        ));
    }
    let carried: HashSet<usize> = pairs.iter().flatten().copied().collect();
    let new_anchors = new.anchors(scrolled, after.keyboard_top);
    let came = new_anchors
        .iter()
        .filter(|&&index| !carried.contains(&index) && !old.shows_in_place(&new.items[index]))
        .count();
    if came * 2 > new_anchors.len() {
        return Some(format!(
            "{came} of the {} elements it identifies by name are new",
            new_anchors.len()
        ));
    }
    None
}

/// The titles `after` shows that `before` did not (rule 2 of [`page_change`]), in alphabetical
/// order: what names the page `after` is to someone who was on `before`.
pub(crate) fn new_titles(before: &UiElement, after: &UiElement) -> Vec<String> {
    let old = Nodes::new(before);
    let new = Nodes::new(after);
    let had = old.titles();
    let mut names: Vec<String> = new
        .titles()
        .difference(&had)
        .filter_map(|(_, label, _)| *label)
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Whether two roots, each an identifier and a label, name different apps.
fn another_app(old: (Option<&str>, Option<&str>), new: (Option<&str>, Option<&str>)) -> bool {
    match (old, new) {
        ((Some(old), _), (Some(new), _)) => old != new,
        ((_, Some(old)), (_, Some(new))) => old != new,
        _ => false,
    }
}

impl Nodes<'_> {
    /// The anchors of [`page_change`], as indices into `items`.
    fn anchors(&self, scrolled: bool, keyboard_top: Option<f64>) -> Vec<usize> {
        (0..self.items.len())
            .filter(|&index| {
                let node = &self.items[index];
                !node.offscreen
                    && !node.in_keyboard
                    && keyboard_top.is_none_or(|top| node.element.center().y < top)
                    && !node.system_clock()
                    && !(node.heading && node.scope == 0)
                    && (!scrolled || node.scope == 0)
                    && (node.identifier.is_some() || node.name().is_some())
                    && self.has_unique_identity(index)
            })
            .collect()
    }

    /// Whether this tree shows, on screen, an element with `node`'s role, identifier, name and
    /// frame, at the same depth of scroll containers.
    fn shows_in_place(&self, node: &Node<'_>) -> bool {
        self.items.iter().any(|other| {
            !other.offscreen
                && other.scope == node.scope
                && other.role == node.role
                && other.identifier == node.identifier
                && other.name() == node.name()
                && other.element.frame == node.element.frame
        })
    }
}

fn title_list(titles: &HashSet<Name<'_>>) -> String {
    let mut names: Vec<String> = titles
        .iter()
        .filter_map(|(_, label, value)| label.or(*value))
        .map(|text| format!("\"{text}\""))
        .collect();
    names.sort();
    names.dedup();
    match names.len() {
        0 => "none".into(),
        _ => names.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Rect;

    fn screen(elements: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 400.0, 800.0))
            .label("Example")
            .children(elements)
    }

    fn at(role: &str, label: &str, y: f64) -> UiElement {
        UiElement::new(role, Rect::new(20.0, y, 200.0, 40.0)).label(label)
    }

    fn navigation(title: &str) -> UiElement {
        UiElement::new("NavigationBar", Rect::new(0.0, 50.0, 400.0, 44.0)).children(vec![at(
            "StaticText",
            title,
            52.0,
        )])
    }

    fn form() -> Vec<UiElement> {
        vec![
            at("StaticText", "Account", 120.0),
            UiElement::new("TextField", Rect::new(20.0, 170.0, 300.0, 40.0)).identifier("email"),
            UiElement::new("SecureTextField", Rect::new(20.0, 220.0, 300.0, 40.0))
                .identifier("password"),
            UiElement::new("Switch", Rect::new(300.0, 270.0, 60.0, 30.0))
                .label("Remember me")
                .value("0"),
            at("StaticText", "Signed out", 320.0),
            at("Button", "Sign In", 400.0),
            at("Button", "Forgot password", 450.0),
        ]
    }

    #[test]
    fn small_changes_keep_the_page() {
        let before = screen(form());
        assert_eq!(page_change(&before, &before, false), None);
        // A switch flips, a field fills and a status label changes.
        let mut after = form();
        after[1].value = Some("someone@example.com".into());
        after[3].value = Some("1".into());
        after[4].label = Some("Checking…".into());
        assert_eq!(page_change(&before, &screen(after.clone()), false), None);
        // The keyboard comes up, with many keys, and goes away again.
        let keys: Vec<UiElement> = "qwertyuiopasdfghjkl"
            .chars()
            .enumerate()
            .map(|(i, key)| {
                UiElement::new("Key", Rect::new(10.0 * i as f64, 650.0, 10.0, 40.0))
                    .label(key.to_string())
            })
            .collect();
        let mut typing = after.clone();
        typing.push(UiElement::new("Keyboard", Rect::new(0.0, 600.0, 400.0, 200.0)).children(keys));
        assert_eq!(
            page_change(&screen(after.clone()), &screen(typing.clone()), false),
            None
        );
        assert_eq!(
            page_change(&screen(typing), &screen(after.clone()), false),
            None
        );
        // The same keys as plain buttons with no keyboard element over them, as an iPhone's tree
        // has them, when the caller says where the keyboard begins.
        let mut flat = after.clone();
        flat.extend("qwertyuiopasdfghjkl".chars().enumerate().map(|(i, key)| {
            UiElement::new("Button", Rect::new(10.0 * i as f64, 650.0, 10.0, 40.0))
                .label(key.to_string())
        }));
        let (plain, flat) = (screen(after.clone()), screen(flat));
        let typing = Page {
            tree: &flat,
            keyboard_top: Some(600.0),
        };
        assert_eq!(page_change(&plain, typing, false), None);
        assert_eq!(page_change(typing, &plain, false), None);
        assert!(page_change(&plain, &flat, false).is_some());
        // An error message appears under the form.
        let mut error = after.clone();
        error.push(at("StaticText", "Wrong password", 500.0));
        assert_eq!(page_change(&screen(after), &screen(error), false), None);
    }

    #[test]
    fn a_new_title_is_a_new_page() {
        let mut list = vec![navigation("Settings")];
        list.extend(form());
        let mut detail = vec![navigation("General")];
        detail.extend(form());
        let change = page_change(&screen(list.clone()), &screen(detail), false).unwrap();
        assert_eq!(
            change,
            "the screen's title changed from \"Settings\" to \"General\""
        );
        // A sheet that brings a title of its own over the same page.
        let mut sheet = list.clone();
        sheet.push(navigation("Share"));
        assert!(page_change(&screen(list), &screen(sheet), false).is_some());
    }

    #[test]
    fn replaced_controls_without_a_title_are_a_new_page() {
        let home = screen(vec![
            at("StaticText", "Welcome back", 120.0),
            at("Button", "Orders", 200.0),
            at("Button", "Profile", 250.0),
            at("Button", "Sign In", 400.0),
        ]);
        let change = page_change(&screen(form()), &home, false).unwrap();
        assert!(change.contains("are no longer on screen"), "{change}");
    }

    #[test]
    fn a_view_that_covers_the_page_is_a_new_page() {
        let mut covered = form();
        covered.push(
            UiElement::new("Other", Rect::new(0.0, 0.0, 400.0, 800.0)).children(
                (0..10)
                    .map(|i| at("Button", &format!("Option {i}"), 100.0 + 50.0 * i as f64))
                    .collect(),
            ),
        );
        let change = page_change(&screen(form()), &screen(covered), false).unwrap();
        assert!(change.contains("are new"), "{change}");
    }

    #[test]
    fn a_root_that_names_no_app_is_judged_by_its_elements() {
        let unnamed = |elements| {
            UiElement::new("Application", Rect::new(0.0, 0.0, 400.0, 800.0)).children(elements)
        };
        assert_eq!(page_change(&screen(form()), &unnamed(form()), false), None);
        assert_eq!(page_change(&unnamed(form()), &screen(form()), false), None);
        let elsewhere = vec![navigation("Elsewhere"), at("Button", "Open", 200.0)];
        assert!(page_change(&screen(form()), &unnamed(elsewhere), false).is_some());
    }

    #[test]
    fn another_app_is_a_new_page() {
        let other = UiElement::new("Application", Rect::new(0.0, 0.0, 400.0, 800.0))
            .label("Other")
            .children(form());
        assert_eq!(
            page_change(&screen(form()), &other, false).as_deref(),
            Some("a different app is in front")
        );
    }

    #[test]
    fn a_scroll_judges_what_is_outside_the_list() {
        let rows = |first: usize| -> UiElement {
            UiElement::new("Table", Rect::new(0.0, 100.0, 400.0, 600.0)).children(
                (first..first + 10)
                    .map(|i| {
                        at(
                            "Cell",
                            &format!("Row {i}"),
                            100.0 + 60.0 * (i - first) as f64,
                        )
                    })
                    .collect(),
            )
        };
        let page = |first| {
            screen(vec![
                navigation("Inbox"),
                rows(first),
                at("Button", "Compose", 740.0),
            ])
        };
        // After a scroll, every row is new, and the page is the same.
        assert_eq!(page_change(&page(0), &page(10), true), None);
        // So is a page with nothing named outside its list but the title, or but one button.
        let only = |outside: UiElement, first| screen(vec![outside, rows(first)]);
        for outside in [navigation("Inbox"), at("Button", "Compose", 740.0)] {
            assert_eq!(
                page_change(&only(outside.clone(), 0), &only(outside, 10), true),
                None
            );
        }
        // That one button giving way to another is a different page.
        assert!(
            page_change(
                &only(at("Button", "Compose", 740.0), 0),
                &only(at("Button", "Send", 740.0), 10),
                true
            )
            .is_some()
        );
        // The same change after a tap is judged on the whole screen.
        assert!(page_change(&page(0), &page(10), false).is_some());
    }
}
