//! Element-directed gestures and checks share a fresh tree, including clipping and overlays.
use std::time::Duration;

use super::args::Args;
use super::call::{ScrollDirection, TapTarget};
use super::exec::{Executor, resolve_clear_of_keyboard};
use super::navigation::keyboard_top;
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
            max_passes: args.int("max_passes", 1, 50)?.unwrap_or(10) as usize,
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
    if let Some(top) = keyboard_top(tree)
        && target.frame.y < top
    {
        rect.height = rect.height.min((top - rect.y).max(0.0));
    }
    rect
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
        return a == b;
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

pub(super) async fn check_point(
    session: &dyn DeviceSession,
    tree: &UiElement,
    target: &UiElement,
    point: Point,
) -> Result<(), ToolFailure> {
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

/// Whether a live hit test at the target's centre finds the target itself. Unlike `check_point`
/// this takes no answer for a no, since the tree may lack what another process shows there.
pub(super) async fn is_under_finger(
    session: &dyn DeviceSession,
    tree: &UiElement,
    target: &UiElement,
) -> Result<bool, ToolFailure> {
    let point = target.center();
    if !viewport(tree, target).contains(point) || covered(tree, target, point) {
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
            TapTarget::Element(query) => {
                resolve_clear_of_keyboard(query, tree).map_err(ToolFailure::Failed)
            }
            TapTarget::Ref(reference) => {
                let fail = |error: RefError| ToolFailure::Failed(error.message(reference));
                let mut refs = ax_refs::lock(&self.host.ax_refs);
                let state = refs
                    .get_mut(device)
                    .ok_or_else(|| fail(RefError::NoSnapshot))?;
                let id = state.check(reference).map_err(fail)?;
                state.resolve(id, tree).map_err(fail)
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
    ) -> Result<ToolOutput, ToolFailure> {
        let tree = unless_cancelled(session.ui_tree()).await??;
        let [from, to] = targets;
        let start = self.element(device, &tree, from)?;
        let end = self.element(device, &tree, to)?;
        let path = [start.tap_point(), end.tap_point()];
        check_point(session, &tree, start, path[0]).await?;
        check_point(session, &tree, end, path[1]).await?;
        session
            .drag(
                &path,
                Duration::from_millis(hold_ms),
                Duration::from_millis(duration_ms),
            )
            .await?;
        Ok(ToolOutput::text(format!(
            "Dragged {} to {}.",
            from.describe(),
            to.describe()
        )))
    }

    pub(super) async fn scroll_to(
        &self,
        session: &dyn DeviceSession,
        device: &str,
        direction: ScrollDirection,
        distance: f64,
        search: &ScrollSearch,
        observed: &mut Option<UiElement>,
    ) -> Result<ToolOutput, ToolFailure> {
        let mut previous = None;
        let mut unchanged = 0;
        for pass in 0..=search.max_passes {
            let tree = unless_cancelled(session.ui_tree()).await??;
            let scope = match &search.inside {
                Some(inside) => self.element(device, &tree, inside)?,
                None => &tree,
            };
            let area = intersection(viewport(&tree, scope), scope.frame);
            if area.width < 2.0 || area.height < 2.0 {
                return Err(ToolFailure::Failed(
                    "The scroll container is outside the visible area.".into(),
                ));
            }
            if let Some(until) = &search.until {
                let in_view = |e: &UiElement| area.contains(e.tap_point()) && visible(&tree, e);
                let found = match until {
                    TapTarget::Element(q) => ui::matches(q, scope).into_iter().any(in_view),
                    TapTarget::Ref(reference) => {
                        let mut refs = ax_refs::lock(&self.host.ax_refs);
                        let fail = |e: RefError| ToolFailure::Failed(e.message(reference));
                        let state = refs
                            .get_mut(device)
                            .ok_or_else(|| fail(RefError::NoSnapshot))?;
                        let id = state.check(reference).map_err(fail)?;
                        match state.resolve(id, &tree) {
                            Ok(e) => contains(scope, e) && in_view(e),
                            Err(RefError::Offscreen) => false,
                            Err(e) => return Err(fail(e)),
                        }
                    }
                    TapTarget::Point(_) => unreachable!(),
                };
                let swipes = if pass == 1 { "swipe" } else { "swipes" };
                if found {
                    *observed = Some(tree);
                    return Ok(ToolOutput::text(format!(
                        "{} is visible after {pass} {swipes}.",
                        until.describe()
                    )));
                }
                unchanged = if previous.as_ref() == Some(scope) {
                    unchanged + 1
                } else {
                    0
                };
                if pass == search.max_passes || unchanged >= 2 {
                    return Err(ToolFailure::Failed(format!(
                        "{} did not come into view after {pass} {swipes}.",
                        until.describe()
                    )));
                }
                previous = Some(scope.clone());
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
            session.swipe(from, to, Duration::from_millis(400)).await?;
            if search.until.is_none() {
                return Ok(ToolOutput::text(format!(
                    "Scrolled {} inside the container.",
                    direction.as_str()
                )));
            }
            pause(Duration::from_millis(250)).await?;
        }
        unreachable!()
    }

    pub(super) async fn set_slider(
        &self,
        session: &dyn DeviceSession,
        device: &str,
        target: &TapTarget,
        wanted: f64,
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
            session
                .drag(
                    &[start, end],
                    Duration::from_millis(100),
                    Duration::from_millis(350),
                )
                .await?;
            before = Some(value);
            pause(Duration::from_millis(200)).await?;
        }
        unreachable!()
    }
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
