//! Element-directed gestures and checks share a fresh tree, including clipping and overlays.
use std::time::Duration;

use super::args::Args;
use super::call::{ScrollDirection, TapTarget};
use super::exec::{Executor, resolve_clear_of_keyboard};
use super::navigation::keyboard_top;
use super::scroll::{self, Axis, Movement};
use super::session::unless_cancelled;
use super::{ToolFailure, ToolOutput};
use crate::ax_refs::{self, RefError, intersection};
use crate::device::{DeviceSession, pause};
use crate::model::{Point, Rect, UiElement};
use crate::ui::{self, ElementQuery, Selector, role_key};
use serde_json::Value;

pub(super) const STATES: &[&str] = &[
    "enabled",
    "disabled",
    "selected",
    "focused",
    "checked",
    "unchecked",
];
pub(super) const PREDICATES: &[&str] = &[
    "visible",
    "hidden",
    "exists",
    "absent",
    "enabled",
    "disabled",
    "selected",
    "focused",
    "checked",
    "unchecked",
];

pub(super) fn query(
    args: &Args,
    include_value: bool,
    exact: bool,
) -> Result<Option<ElementQuery>, ToolFailure> {
    let selector = Selector {
        label: args.non_empty("label")?,
        value: if include_value {
            args.string("value")?
        } else {
            None
        },
        identifier: args.non_empty("identifier")?,
        role: args.non_empty("role")?,
        state: args.choice("state", STATES)?.map(str::to_owned),
    };
    if selector == Selector::default() {
        return Ok(None);
    }
    if !exact && selector.state.is_none() {
        match (
            &selector.label,
            &selector.identifier,
            &selector.value,
            &selector.role,
        ) {
            (Some(s), None, None, None) => return Ok(Some(ElementQuery::Label(s.clone()))),
            (None, Some(s), None, None) => return Ok(Some(ElementQuery::Identifier(s.clone()))),
            (None, None, Some(s), None) if !s.is_empty() => {
                return Ok(Some(ElementQuery::Value(s.clone())));
            }
            (None, None, None, Some(s)) => return Ok(Some(ElementQuery::Role(s.clone()))),
            _ => {}
        }
    }
    Ok(Some(ElementQuery::All(Box::new(selector))))
}

pub(super) fn endpoint(args: &Args, key: &str) -> Result<TapTarget, ToolFailure> {
    let invalid = || args.invalid(key, "a label, #identifier, @eN or selector object");
    match args.value(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            if ax_refs::is_element_ref(s) {
                Ok(TapTarget::Ref(s.clone()))
            } else if let Some(id) = s.strip_prefix('#') {
                if id.is_empty() {
                    return Err(invalid());
                }
                Ok(TapTarget::Element(ElementQuery::Identifier(id.to_owned())))
            } else {
                Ok(TapTarget::Element(ElementQuery::Label(s.clone())))
            }
        }
        Some(Value::Object(fields)) => {
            if fields.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "label" | "identifier" | "state" | "role" | "value" | "ref"
                )
            }) {
                return Err(invalid());
            }
            let nested = Args::new(args.tool, fields);
            match (nested.non_empty("ref")?, query(&nested, true, true)?) {
                (Some(r), None) if ax_refs::is_element_ref(&r) => Ok(TapTarget::Ref(r)),
                (None, Some(q)) => Ok(TapTarget::Element(q)),
                _ => Err(invalid()),
            }
        }
        _ => Err(invalid()),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollSearch {
    inside: Option<TapTarget>,
    until: Option<TapTarget>,
    max_passes: usize,
    /// `distance` when given with `until`: the most each drag may move the content, as a share
    /// of the viewport.
    step: Option<f64>,
}

impl ScrollSearch {
    pub(super) fn parse(args: &Args) -> Result<Option<Box<Self>>, ToolFailure> {
        if args.has("max_passes") && !args.has("until") {
            return Err(args.invalid("max_passes", "used with until"));
        }
        if !args.has("inside") && !args.has("until") {
            return Ok(None);
        }
        let optional = |name| args.has(name).then(|| endpoint(args, name)).transpose();
        Ok(Some(Box::new(Self {
            inside: optional("inside")?,
            until: optional("until")?,
            max_passes: args
                .int("max_passes", 1, 50)?
                .unwrap_or(super::defaults::SCROLL_PASSES) as usize,
            step: args.number("distance")?,
        })))
    }
}

fn contains(node: &UiElement, target: &UiElement) -> bool {
    std::ptr::eq(node, target) || node.children.iter().any(|child| contains(child, target))
}

// Only clipping containers limit their descendants. Zero-sized layout groups are common.
fn viewport(tree: &UiElement, target: &UiElement) -> Rect {
    fn find(node: &UiElement, target: &UiElement, mut rect: Rect) -> Option<Rect> {
        if std::ptr::eq(node, target) {
            return Some(rect);
        }
        if node.frame.width > 0.0
            && node.frame.height > 0.0
            && std::iter::once(&node.role)
                .chain(&node.traits)
                .any(|t| ax_refs::SCROLL_ROLES.contains(&role_key(t).as_str()))
        {
            rect = intersection(rect, node.frame);
        }
        node.children
            .iter()
            .find_map(|child| find(child, target, rect))
    }
    let mut rect = find(tree, target, tree.frame).unwrap_or_default();
    if let Some(bar) = top_bar(tree, target, target.tap_point())
        && bar.certain
        && bar.bottom > rect.y
    {
        rect.height = (rect.height - (bar.bottom - rect.y)).max(0.0);
        rect.y = bar.bottom;
    }
    if let Some(top) = keyboard_top(tree)
        && target.frame.y < top
    {
        rect.height = rect.height.min((top - rect.y).max(0.0));
    }
    rect
}

/// How far below the top of the content a navigation bar may reach: the status bar, a bar and a
/// large title.
const TOP_BAR_REACH: f64 = 160.0;
/// The tallest an element of a bar is.
const BAR_ITEM_HEIGHT: f64 = 100.0;

/// Elements over the top of the content that may belong to a bar the tree does not name. Apps that
/// draw a list under a translucent navigation bar often report no bar at all, only its back button
/// and title beside the full-screen container that scrolls under them. A touch there lands on the
/// bar, while a hit test sees through the bar to the row below it.
pub(super) struct TopBar<'a> {
    /// Where the bar ends, in points from the top.
    bottom: f64,
    /// The bar's element nearest the target, to name it.
    beside: &'a UiElement,
    /// Whether the elements make a navigation bar (a title centred over the content) and the
    /// content scrolls under it. Without both, the elements may as well be a button floating over
    /// a map or a list, which a touch beside them reaches.
    certain: bool,
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x - 1.0
        && inner.y >= outer.y - 1.0
        && inner.x + inner.width <= outer.x + outer.width + 1.0
        && inner.y + inner.height <= outer.y + outer.height + 1.0
}

fn bottom_of(rect: Rect) -> f64 {
    rect.y + rect.height
}

/// Whether the content between `node` and `target` scrolls: a container on the way says so, or
/// holds something that reaches past its own frame.
fn scrolls(node: &UiElement, target: &UiElement) -> bool {
    if std::ptr::eq(node, target) {
        return false;
    }
    let sized = |r: Rect| r.width > 0.0 && r.height > 0.0;
    let says = std::iter::once(&node.role)
        .chain(&node.traits)
        .any(|t| ax_refs::SCROLL_ROLES.contains(&role_key(t).as_str()));
    let overflows = sized(node.frame)
        && node.children.iter().any(|child| {
            sized(child.frame)
                && (child.frame.y < node.frame.y - 1.0
                    || bottom_of(child.frame) > bottom_of(node.frame) + 1.0)
        });
    says || overflows
        || node
            .children
            .iter()
            .find(|child| contains(child, target))
            .is_some_and(|child| scrolls(child, target))
}

fn centered_heading(element: &UiElement, content: Rect) -> bool {
    std::iter::once(&element.role)
        .chain(&element.traits)
        .any(|role| matches!(role_key(role).as_str(), "heading" | "header"))
        && (element.frame.center().x - content.center().x).abs() <= content.width * 0.08
}

/// UIKit can list a scroll view's rows directly beside a group for the navigation bar. The
/// group has the bar's full frame and an identifier matching its heading.
fn bar_over_flat_rows<'a>(node: &'a UiElement, target: &UiElement) -> Option<TopBar<'a>> {
    let content = node.frame;
    if target.frame.width < content.width * 0.8
        || target.frame.y >= content.y + TOP_BAR_REACH
        || !scrolls(node, target)
    {
        return None;
    }
    node.children.iter().find_map(|group| {
        let frame = group.frame;
        if std::ptr::eq(group, target)
            || role_key(&group.role) != "group"
            || frame.width < content.width * 0.8
            || frame.height <= 0.0
            || frame.height > BAR_ITEM_HEIGHT
            || bottom_of(frame) > content.y + TOP_BAR_REACH
            || !inside(frame, content)
            || intersection(frame, target.frame).height <= 0.0
        {
            return None;
        }
        let name = group
            .identifier
            .as_deref()
            .filter(|name| !name.is_empty())?;
        let title = node.children.iter().chain(&group.children).find(|item| {
            item.label.as_deref() == Some(name)
                && inside(item.frame, frame)
                && centered_heading(item, content)
        })?;
        Some(TopBar {
            bottom: bottom_of(frame),
            beside: title,
            certain: true,
        })
    })
}

/// The bar over the top of the content that holds `target`, as it bears on a touch at `point`.
pub(super) fn top_bar<'a>(
    tree: &'a UiElement,
    target: &UiElement,
    point: Point,
) -> Option<TopBar<'a>> {
    let mut found: Option<TopBar<'a>> = None;
    let mut node = tree;
    while !std::ptr::eq(node, target) {
        let Some(on_path) = node.children.iter().find(|child| contains(child, target)) else {
            break;
        };
        if std::ptr::eq(on_path, target)
            && let Some(bar) = bar_over_flat_rows(node, target)
        {
            return Some(bar);
        }
        let content = on_path.frame;
        let items: Vec<&UiElement> = if content.width > 0.0 && content.height > TOP_BAR_REACH * 2.0
        {
            node.children
                .iter()
                .filter(|child| !std::ptr::eq(*child, on_path))
                .filter(|child| {
                    let f = child.frame;
                    f.width > 0.0
                        && f.height > 0.0
                        && f.height <= BAR_ITEM_HEIGHT
                        && inside(f, content)
                        && bottom_of(f) <= content.y + TOP_BAR_REACH
                })
                .collect()
        } else {
            Vec::new()
        };
        let back = |e: &UiElement| {
            role_key(&e.role) == "button"
                && e.frame.x <= content.x + content.width * 0.15
                && e.frame.width <= content.width * 0.3
        };
        let title = |e: &UiElement| centered_heading(e, content);
        // The row of the lowest navigation item: every item level with it.
        let row = items
            .iter()
            .filter(|e| back(e) || title(e))
            .max_by(|a, b| bottom_of(a.frame).total_cmp(&bottom_of(b.frame)));
        let level = if let Some(anchor) = row {
            let (top, bottom) = (anchor.frame.y, bottom_of(anchor.frame));
            let level = || {
                items
                    .iter()
                    .filter(move |e| e.frame.y < bottom && bottom_of(e.frame) > top)
            };
            // A close or menu button alone at the leading edge floats over as many lists as it
            // sits in a bar of, so only a title proves the bar.
            let titled = level().any(|e| title(e));
            let bottom = level().map(|e| bottom_of(e.frame)).fold(bottom, f64::max);
            // A row nearly as wide as the content that starts under the bar has been scrolled
            // there: content that does not scroll starts below its bar.
            let row_under = on_path.children.iter().any(|child| {
                child.frame.width >= content.width * 0.8
                    && child.frame.height > 0.0
                    && child.frame.height < content.height * 0.5
                    && child.frame.y < bottom
            });
            Some(TopBar {
                bottom,
                beside: anchor,
                certain: titled && (row_under || scrolls(on_path, target)),
            })
        } else if scrolls(on_path, target) {
            // No navigation bar: only an item level with the touch may take it.
            items
                .iter()
                .filter(|e| e.frame.y <= point.y && point.y < bottom_of(e.frame))
                .max_by(|a, b| bottom_of(a.frame).total_cmp(&bottom_of(b.frame)))
                .map(|e| TopBar {
                    bottom: bottom_of(e.frame),
                    beside: e,
                    certain: false,
                })
        } else {
            None
        };
        if let Some(level) = level {
            let better = match &found {
                None => true,
                Some(old) => (level.certain, level.bottom) > (old.certain, old.bottom),
            };
            if better {
                found = Some(level);
            }
        }
        node = on_path;
    }
    found
}

/// A note for a touch at `point` that a bar may take, when the tree does not prove that one does.
pub(super) fn bar_note(tree: &UiElement, target: &UiElement, point: Point) -> String {
    match top_bar(tree, target, point) {
        Some(bar) if !bar.certain && point.y < bar.bottom => format!(
            " Note: {} is level with {} at the top of the screen; if that is part of a bar, the bar may have taken the touch.",
            ui::display_name(target),
            ui::display_name(bar.beside)
        ),
        _ => String::new(),
    }
}

fn covered(node: &UiElement, target: &UiElement, point: Point) -> bool {
    let role = role_key(&node.role);
    let modal = matches!(
        role.as_str(),
        "alert" | "alertdialog" | "dialog" | "actionsheet"
    );
    if (modal
        || (node.frame.contains(point)
            && matches!(
                role.as_str(),
                "sheet"
                    | "popover"
                    | "menu"
                    | "navigationbar"
                    | "tabbar"
                    | "toolbar"
                    | "keyboard"
                    | "overlay"
            )))
        && node.frame.width > 0.0
        && node.frame.height > 0.0
        && !contains(node, target)
    {
        return true;
    }
    node.children
        .iter()
        .any(|child| covered(child, target, point))
}

fn visible(tree: &UiElement, element: &UiElement) -> bool {
    let point = element.tap_point();
    element.frame.width > 0.0
        && element.frame.height > 0.0
        && viewport(tree, element).contains(point)
        && !covered(tree, element, point)
}

fn same_hit(node: &UiElement, hit: &UiElement) -> bool {
    if let (Some(a), Some(b)) = (&node.identifier, &hit.identifier)
        && !a.is_empty()
        && !b.is_empty()
    {
        // Repeated rows share identifiers: one in another place is a look-alike, not this one.
        let shared = intersection(node.frame, hit.frame);
        let placed = |frame: Rect| frame.width > 0.0 && frame.height > 0.0;
        return a == b && (!placed(node.frame) || !placed(hit.frame) || placed(shared));
    }
    role_key(&node.role) == role_key(&hit.role)
        && (node.label == hit.label || node.label.is_none() || hit.label.is_none())
        && (node.frame.center().x - hit.frame.center().x).abs() <= 2.0
        && (node.frame.center().y - hit.frame.center().y).abs() <= 2.0
}

fn related(node: &UiElement, target: &UiElement, hit: &UiElement, below: bool) -> bool {
    let below = below || std::ptr::eq(node, target);
    (same_hit(node, hit) && (below || contains(node, target)))
        || node
            .children
            .iter()
            .any(|child| related(child, target, hit, below))
}

/// Refuses a touch at `point` when the elements show a navigation bar over it. Asked before the
/// live checks, which at best say that they found something else there.
pub(super) fn check_bar(
    tree: &UiElement,
    target: &UiElement,
    point: Point,
) -> Result<(), ToolFailure> {
    match top_bar(tree, target, point) {
        Some(bar) if bar.certain && point.y < bar.bottom => Err(ToolFailure::Failed(format!(
            "{} is under the bar at the top of the screen, beside {}, at {}. Scroll it into view. No touch was sent.",
            ui::display_name(target),
            ui::display_name(bar.beside),
            ui::format::point(point)
        ))),
        _ => Ok(()),
    }
}

/// The least height of a target a touch beside a navigation bar may use. The bar's items say
/// where it ends only roughly.
const CLEAR_OF_BAR: f64 = 20.0;

/// Where a touch on `target` may go when the elements show a navigation bar over the top of the
/// content: `clip` without the part under the bar, and the target's tap point, or the middle of
/// what shows of it below the bar when the tap point is under it. Refuses a target that shows too
/// little below the bar to be touched clear of it.
pub(super) fn clear_of_bar(
    tree: &UiElement,
    target: &UiElement,
    clip: Rect,
) -> Result<(Rect, Point), ToolFailure> {
    let wanted = target.tap_point();
    let Some(bar) = top_bar(tree, target, wanted).filter(|bar| bar.certain) else {
        return Ok((clip, wanted));
    };
    let top = clip.y.max(bar.bottom);
    let clip = Rect::new(clip.x, top, clip.width, (bottom_of(clip) - top).max(0.0));
    let visible = intersection(clip, target.frame);
    if visible.width <= 0.0 || visible.height < CLEAR_OF_BAR {
        return Err(ToolFailure::Failed(format!(
            "{} is under the bar at the top of the screen, beside {}. Scroll it into view first. No touch was sent.",
            ui::display_name(target),
            ui::display_name(bar.beside)
        )));
    }
    let point = if visible.contains(wanted) {
        wanted
    } else {
        visible.center()
    };
    Ok((clip, point))
}

pub(super) async fn check_point(
    session: &dyn DeviceSession,
    tree: &UiElement,
    target: &UiElement,
    point: Point,
) -> Result<(), ToolFailure> {
    check_bar(tree, target, point)?;
    if !viewport(tree, target).contains(point) || covered(tree, target, point) {
        return Err(ToolFailure::Failed(format!(
            "{} is offscreen or covered. Dismiss the overlay or scroll it into view.",
            ui::display_name(target)
        )));
    }
    if let Some(hit) = unless_cancelled(session.hit_test(point)).await??
        && hit.frame.contains(point)
        && !related(tree, target, &hit, false)
    {
        return Err(ToolFailure::Failed(format!(
            "{} is covered by {} at {}. No touch was sent.",
            ui::display_name(target),
            ui::display_name(&hit),
            ui::format::point(point)
        )));
    }
    Ok(())
}

/// Whether a live hit test where a tap on the target lands finds the target itself. Unlike
/// `check_point` this takes no answer for a no, since the tree may lack what another process shows
/// there.
pub(super) async fn is_under_finger(
    session: &dyn DeviceSession,
    tree: &UiElement,
    target: &UiElement,
) -> Result<bool, ToolFailure> {
    let point = target.tap_point();
    // Near a bar the caller takes the full path, which refuses or notes it.
    if !viewport(tree, target).contains(point)
        || covered(tree, target, point)
        || top_bar(tree, target, point).is_some_and(|bar| point.y < bar.bottom)
    {
        return Ok(false);
    }
    Ok(matches!(
        unless_cancelled(session.hit_test(point)).await?,
        Ok(Some(hit)) if hit.frame.contains(point)
            && !ui::contains_web_content(&hit)
            && related(tree, target, &hit, false)
    ))
}

pub(super) async fn assert_ui(
    session: &dyn DeviceSession,
    query: &ElementQuery,
    predicate: &str,
) -> Result<ToolOutput, ToolFailure> {
    let tree = unless_cancelled(session.ui_tree()).await??;
    let found = ui::matches(query, &tree);
    let passed = match predicate {
        "exists" => !found.is_empty(),
        "absent" => found.is_empty(),
        "visible" => found.iter().any(|e| visible(&tree, e)),
        "hidden" => !found.iter().any(|e| visible(&tree, e)),
        state => found.iter().any(|e| ui::has_state(e, state)),
    };
    let count = found.len();
    let noun = if count == 1 { "element" } else { "elements" };
    let detail = format!(
        "{} {predicate} ({count} matching {noun}).",
        query.description()
    );
    if passed {
        Ok(ToolOutput::text(format!("Verified {detail}")))
    } else {
        Err(ToolFailure::Failed(format!(
            "Assertion failed: expected {detail}"
        )))
    }
}

impl Executor<'_> {
    pub(super) fn element<'a>(
        &self,
        device: &str,
        tree: &'a UiElement,
        target: &TapTarget,
    ) -> Result<&'a UiElement, ToolFailure> {
        match target {
            TapTarget::Element(query) | TapTarget::ElementAt(query, _) => {
                resolve_clear_of_keyboard(query, tree).map_err(ToolFailure::Failed)
            }
            TapTarget::Ref(reference) | TapTarget::RefAt(reference, _) => {
                let fail = |error: RefError| ToolFailure::Failed(error.message(reference));
                let mut refs = ax_refs::lock(&self.host.ax_refs, self.refs);
                let state = refs
                    .get_mut(device)
                    .ok_or_else(|| fail(RefError::NoSnapshot))?;
                let id = state.check(reference).map_err(fail)?;
                state
                    .resolve(id, tree)
                    .map(|target| target.element)
                    .map_err(fail)
            }
            TapTarget::Point(_) => {
                Err(ToolFailure::Invalid("Expected an element selector.".into()))
            }
        }
    }

    pub(super) async fn drag_elements(
        &self,
        session: &dyn DeviceSession,
        device: &str,
        targets: [&TapTarget; 2],
        hold_ms: u64,
        duration_ms: u64,
        parsed: &super::call::ParsedCall,
    ) -> Result<ToolOutput, ToolFailure> {
        let tree = unless_cancelled(session.ui_tree()).await??;
        let [from, to] = targets;
        let start = self.element(device, &tree, from)?;
        let end = self.element(device, &tree, to)?;
        let path = [start.tap_point(), end.tap_point()];
        check_point(session, &tree, start, path[0]).await?;
        check_point(session, &tree, end, path[1]).await?;
        self.before_input(device).await?;
        let hold = Duration::from_millis(hold_ms);
        let duration = Duration::from_millis(duration_ms);
        self.run_gesture(
            parsed,
            device,
            hold + duration,
            session.drag(&path, hold, duration),
            format!("Dragged {} to {}.", from.describe(), to.describe()),
            || format!("Started dragging {}", from.describe()),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn scroll_to(
        &self,
        session: &dyn DeviceSession,
        device: &str,
        direction: ScrollDirection,
        distance: f64,
        search: &ScrollSearch,
        stop_before_lift: bool,
        observed: &mut Option<UiElement>,
    ) -> Result<ToolOutput, ToolFailure> {
        let Some(until) = &search.until else {
            return self
                .scroll_inside(
                    session,
                    device,
                    direction,
                    distance,
                    search,
                    stop_before_lift,
                )
                .await;
        };
        let axis = Axis::of(direction);
        let noun = |n: usize| if n == 1 { "drag" } else { "drags" };
        let mut drags = 0;
        // Which lane across the viewport the drags use, whether a drag in it has moved the
        // content, and how many lanes were given up on because the content did not move.
        let mut lane = 0;
        let mut lane_works = false;
        let mut lanes_tried = 1;
        // How much shorter than planned the drags are kept (see `scroll::drag`), after a drag
        // that moved nothing: its start may have been on a bar at the list's edge.
        let mut shorten = 0.0;
        // What the drags so far showed: the span along the axis where the content moves, and
        // how far it moves per point of finger travel.
        let mut band: Option<(f64, f64)> = None;
        let mut gain = 1.0_f64;
        let mut tree = unless_cancelled(session.ui_tree()).await??;
        // Whether `tree` was read right after a drag and not yet seen to be at rest. A drag
        // leaves no momentum, so one read is enough to measure it by; a target found in view
        // is confirmed on a second read before it is reported.
        let mut fresh = false;
        loop {
            let scope = self.scope(device, &tree, search)?;
            // Without `inside`, the content scrolls in the largest container that says it
            // scrolls; failing that, somewhere on the screen, which the first drag measures.
            let container = match search.inside {
                Some(_) => Some(scope),
                None => scroll::largest_container(scope),
            };
            let frame = container.unwrap_or(scope).frame;
            let area = intersection(viewport(&tree, container.unwrap_or(scope)), frame);
            if area.width < 2.0 || area.height < 2.0 {
                return Err(ToolFailure::Failed(
                    "The scroll container is outside the visible area.".into(),
                ));
            }
            let offscreen = match self.locate(device, &tree, scope, area, until)? {
                Located::Visible => {
                    if fresh {
                        fresh = false;
                        let rested = scroll::read_at_rest(session, Some(tree.clone())).await?;
                        if rested != tree {
                            tree = rested;
                            continue;
                        }
                    }
                    *observed = Some(tree);
                    return Ok(ToolOutput::text(format!(
                        "{} is visible after {drags} {}.",
                        until.describe(),
                        noun(drags)
                    )));
                }
                Located::Offscreen(frames) => frames,
            };
            if drags >= search.max_passes {
                return Err(ToolFailure::Failed(format!(
                    "{} did not come into view after {drags} {} (max_passes).",
                    until.describe(),
                    noun(drags)
                )));
            }
            // A target the tree already places beyond the edge is brought to the middle
            // directly; otherwise the content is paged through with overlap.
            let jump = offscreen
                .iter()
                .filter_map(|frame| scroll::jump(area, axis, *frame))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let (_, area_extent) = match axis {
                Axis::Vertical => (area.y, area.height),
                Axis::Horizontal => (area.x, area.width),
            };
            let (extent, fraction) = match band {
                Some((low, high)) => (high - low, scroll::PAGE_FRACTION),
                None if container.is_some() => (area_extent, scroll::PAGE_FRACTION),
                None => (area_extent, scroll::FIRST_PAGE_FRACTION),
            };
            let page = extent * fraction.min(search.step.unwrap_or(1.0));
            let (reveal, wanted) = jump.unwrap_or((direction, page));
            let region = scroll::safe_region(tree.frame, area);
            let (from, to, used) =
                plan_drag(&tree, scope, region, reveal, wanted / gain, lane, shorten).ok_or_else(
                    || ToolFailure::Failed("The scroll container is covered.".into()),
                )?;
            if search.inside.is_some() {
                // The drag starts in the clipped area, which may exclude the container's center.
                // A hit on one of its rows is expected. A hit on an unrelated view is not.
                check_point(session, &tree, scope, from).await?;
            }
            let travel = (to.x - from.x).abs().max((to.y - from.y).abs());
            self.before_input(device).await?;
            scroll::glide(session, from, to).await?;
            // The first drag confirms input. The count and any changes of direction
            // would say something about what the search found.
            if drags == 0 {
                self.report
                    .sent_once("Sent a scroll for the search.".into());
            }
            drags += 1;
            self.before_input(device).await?;
            let mut after = unless_cancelled(session.ui_tree()).await??;
            let measure = |after: &UiElement| match self.scope(device, after, search) {
                Ok(next) => scroll::movement(scope, next, axis, area),
                Err(_) => Movement::Unknown,
            };
            let mut moved = measure(&after);
            if moved == Movement::Still {
                // Before taking the content for stuck, make sure the read was not taken before
                // the screen caught up with the finger.
                let rested = scroll::read_at_rest(session, Some(after.clone())).await?;
                if rested != after {
                    after = rested;
                    moved = measure(&after);
                }
            }
            fresh = true;
            let next = self.scope(device, &after, search).ok();
            // How far back to drag, for content that may have moved past a whole viewport
            // between two reads: what lay between was never seen.
            let mut back = None;
            match moved {
                Movement::Still => {
                    // The content did not move. Either it is at its end, or the drag started on
                    // something that does not scroll it: a bar at the list's edge, which a
                    // shorter drag starting farther in avoids, or something in its lane, which
                    // another lane avoids. Both are tried before the end is taken for granted.
                    if shorten < SHORTER {
                        shorten = SHORTER;
                    } else if !lane_works && lanes_tried < 3 && used + 1 < scroll::LANES.len() {
                        lane = used + 1;
                        lanes_tried += 1;
                    } else {
                        let end = scroll::end_name(reveal);
                        let reason = if lane_works {
                            format!("the content reached its {end}")
                        } else {
                            format!(
                                "the content did not move when dragged from {lanes_tried} places, so it is at its {end} or does not scroll that way"
                            )
                        };
                        return Err(ToolFailure::Failed(format!(
                            "{} did not come into view: {reason} after {drags} {}.",
                            until.describe(),
                            noun(drags)
                        )));
                    }
                }
                Movement::Moved(shift) => {
                    lane = used;
                    lane_works = true;
                    if travel >= 1.0 {
                        gain = (shift.abs() / travel).clamp(1.0, scroll::MAX_GAIN);
                    }
                    if let Some(next) = next
                        && let Some(seen) = scroll::moving_band(scope, next, axis, area)
                    {
                        band = Some(match band {
                            Some((low, high)) => (low.min(seen.0), high.max(seen.1)),
                            None => seen,
                        });
                    }
                    let viewport = band.map_or(area_extent, |(low, high)| high - low);
                    if jump.is_none() && shift.abs() > viewport + 1.0 {
                        back = Some((shift.abs() - page) / gain);
                    }
                }
                Movement::Unknown => {
                    lane = used;
                    // Nothing seen before the drag is still there. For a page that should
                    // have kept some of it in view, the content moved farther than the
                    // viewport: undo the drag and page more gently.
                    if jump.is_none() && scroll::has_anchors(scope) && gain < scroll::MAX_GAIN {
                        back = Some(travel);
                        gain *= 2.0;
                    }
                }
            }
            tree = after;
            if let Some(back) = back
                && drags < search.max_passes
            {
                let reverse = match reveal {
                    ScrollDirection::Down => ScrollDirection::Up,
                    ScrollDirection::Up => ScrollDirection::Down,
                    ScrollDirection::Right => ScrollDirection::Left,
                    ScrollDirection::Left => ScrollDirection::Right,
                };
                let next = self.scope(device, &tree, search)?;
                let region = scroll::safe_region(tree.frame, area);
                if let Some((from, to, _)) =
                    plan_drag(&tree, next, region, reverse, back, lane, shorten)
                {
                    scroll::glide(session, from, to).await?;
                    drags += 1;
                    tree = unless_cancelled(session.ui_tree()).await??;
                }
            }
        }
    }

    /// The container a scroll works in: the `inside` element, or the whole screen.
    fn scope<'a>(
        &self,
        device: &str,
        tree: &'a UiElement,
        search: &ScrollSearch,
    ) -> Result<&'a UiElement, ToolFailure> {
        match &search.inside {
            Some(inside) => self.element(device, tree, inside),
            None => Ok(tree),
        }
    }

    /// Whether the `until` target is in view in `area`, and if not, the frames of the matches
    /// the tree places elsewhere (none for a ref, whose frame is not used to aim).
    fn locate(
        &self,
        device: &str,
        tree: &UiElement,
        scope: &UiElement,
        area: Rect,
        until: &TapTarget,
    ) -> Result<Located, ToolFailure> {
        let in_view = |e: &UiElement| area.contains(e.tap_point()) && visible(tree, e);
        match until {
            TapTarget::Element(q) | TapTarget::ElementAt(q, _) => {
                let found = ui::matches(q, scope);
                if found.iter().any(|e| in_view(e)) {
                    return Ok(Located::Visible);
                }
                Ok(Located::Offscreen(found.iter().map(|e| e.frame).collect()))
            }
            TapTarget::Ref(reference) | TapTarget::RefAt(reference, _) => {
                let mut refs = ax_refs::lock(&self.host.ax_refs, self.refs);
                let fail = |e: RefError| ToolFailure::Failed(e.message(reference));
                let state = refs
                    .get_mut(device)
                    .ok_or_else(|| fail(RefError::NoSnapshot))?;
                let id = state.check(reference).map_err(fail)?;
                match state.resolve(id, tree) {
                    Ok(target) if contains(scope, target.element) && in_view(target.element) => {
                        Ok(Located::Visible)
                    }
                    Ok(_) | Err(RefError::Offscreen) => Ok(Located::Offscreen(Vec::new())),
                    Err(e) => Err(fail(e)),
                }
            }
            TapTarget::Point(_) => unreachable!(),
        }
    }

    /// One swipe inside a container (`scroll` with `inside` and no `until`).
    async fn scroll_inside(
        &self,
        session: &dyn DeviceSession,
        device: &str,
        direction: ScrollDirection,
        distance: f64,
        search: &ScrollSearch,
        stop_before_lift: bool,
    ) -> Result<ToolOutput, ToolFailure> {
        let tree = unless_cancelled(session.ui_tree()).await??;
        let scope = self.scope(device, &tree, search)?;
        let area = intersection(viewport(&tree, scope), scope.frame);
        if area.width < 2.0 || area.height < 2.0 {
            return Err(ToolFailure::Failed(
                "The scroll container is outside the visible area.".into(),
            ));
        }
        let (from, to) = super::exec::scroll_points(area, direction, distance.min(0.95));
        // The swipe starts in the clipped area, which may exclude the container's center.
        // A hit on one of its rows is expected. A hit on an unrelated view is not.
        if search.inside.is_some() {
            check_point(session, &tree, scope, from).await?;
        } else if covered(&tree, scope, from) {
            return Err(ToolFailure::Failed(
                "The scroll container is covered.".into(),
            ));
        }
        self.before_input(device).await?;
        let duration = Duration::from_millis(400);
        if stop_before_lift {
            crate::device::controlled_swipe(session, from, to, duration).await?;
        } else {
            session.swipe(from, to, duration).await?;
        }
        let sent = format!("Scrolled {} inside the container.", direction.as_str());
        self.report.sent_once(sent.clone());
        Ok(ToolOutput::text(sent))
    }

    pub(super) async fn set_slider(
        &self,
        session: &dyn DeviceSession,
        device: &str,
        target: &TapTarget,
        wanted: f64,
        parsed: &super::call::ParsedCall,
    ) -> Result<ToolOutput, ToolFailure> {
        let mut identity = None;
        let mut correction = 0.0;
        let mut before = None;
        for attempt in 0..=2 {
            let tree = unless_cancelled(session.ui_tree()).await??;
            let slider = self.element(device, &tree, target)?;
            let frame = slider.frame;
            if !matches!(role_key(&slider.role).as_str(), "slider" | "seekbar")
                || frame.width < 3.0
                || frame.width <= frame.height
                || frame.height <= 0.0
                || !slider.is_enabled
            {
                return Err(ToolFailure::Failed(
                    "Expected an enabled horizontal slider.".into(),
                ));
            }
            let key = (slider.identifier.clone(), slider.label.clone(), frame);
            if identity.as_ref().is_some_and(|saved| saved != &key) {
                return Err(ToolFailure::Failed(
                    "The slider moved or changed during verification.".into(),
                ));
            }
            identity = Some(key);
            let value = slider.value.as_deref().and_then(percent).ok_or_else(|| {
                ToolFailure::Failed(
                    "Cannot verify the slider. Expected a percentage or normalized accessibility value.".into(),
                )
            })?;
            if (value - wanted).abs() <= 1.0 {
                return Ok(ToolOutput::text(format!(
                    "Verified {} at {value}% (requested {wanted}%).",
                    target.describe()
                )));
            }
            if attempt == 2 || before == Some(value) {
                return Err(ToolFailure::Failed(format!(
                    "Slider verification failed. Requested {wanted}%, read {value}%."
                )));
            }
            if attempt > 0 {
                correction = wanted - value;
            }
            let inset = (frame.height / 2.0).min(15.0);
            let width = frame.width - 2.0 * inset;
            let point = |v: f64| {
                Point::new(
                    frame.x + (inset + v * width / 100.0).clamp(1.0, frame.width - 1.0),
                    frame.center().y,
                )
            };
            let start = point(value);
            let end = point(wanted + correction);
            check_point(session, &tree, slider, start).await?;
            check_point(session, &tree, slider, end).await?;
            if attempt == 0 {
                self.before_input(device).await?;
            } else if let Some(output) = self.before_more_input(device, parsed).await? {
                return Ok(output);
            }
            session
                .drag(
                    &[start, end],
                    Duration::from_millis(100),
                    Duration::from_millis(350),
                )
                .await?;
            self.report.sent_once("Dragged the slider.".into());
            before = Some(value);
            pause(Duration::from_millis(200)).await?;
        }
        unreachable!()
    }
}

/// The `pull` (see `scroll::drag`) a targeted scroll keeps once a drag moved nothing.
const SHORTER: f64 = 0.2;

/// Where a scroll target is: in view, or elsewhere in the tree at these frames.
enum Located {
    Visible,
    Offscreen(Vec<Rect>),
}

/// The drag that reveals `length` points toward `reveal` inside `region`, in the first lane from
/// `lane` on whose start nothing takes the drag for itself and nothing covers the container. A
/// covered start is moved inward along the axis, which shortens the drag; `shorten` is the
/// least it is shortened by. Returns the lane used.
fn plan_drag(
    tree: &UiElement,
    scope: &UiElement,
    region: Rect,
    reveal: ScrollDirection,
    length: f64,
    lane: usize,
    shorten: f64,
) -> Option<(Point, Point, usize)> {
    for index in (lane..scroll::LANES.len()).chain(0..lane) {
        for pull in [0.0, 0.1, 0.2, 0.3]
            .into_iter()
            .filter(|pull| *pull >= shorten)
        {
            let (from, to) = scroll::drag(region, reveal, length, scroll::LANES[index], pull);
            if (to.x - from.x).abs().max((to.y - from.y).abs()) < 1.0 {
                break;
            }
            if scroll::lane_is_clear(scope, from) && !covered(tree, scope, from) {
                return Some((from, to, index));
            }
        }
    }
    None
}

fn percent(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let mut v = raw
        .trim_end_matches('%')
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()?;
    if !raw.ends_with('%') && (0.0..=1.0).contains(&v) {
        v *= 100.0;
    }
    (0.0..=100.0).contains(&v).then_some(v)
}
