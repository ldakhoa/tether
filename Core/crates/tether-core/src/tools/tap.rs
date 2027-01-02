//! Narrow checks for direct iOS Simulator taps. A previous observation can
//! tell us where to look, but only live reads can authorize a tap or confirm it.

use super::call::{ActionObservation, TapTarget, WaitCondition};
use super::exec::{resolve_clear_of_keyboard, same_place};
use super::look::{Look, SETTLED};
use super::session::unless_cancelled;
use super::{ToolFailure, ToolHost, settings};
use crate::ax_refs::{self, RefOwner};
use crate::device::{DeviceSession, pause};
use crate::model::{Point, Rect, UiElement};
use crate::ui::{self, ElementQuery};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

/// An element that is moving is somewhere else after this long.
pub(super) const MOVED: Duration = Duration::from_millis(100);

fn enabled(session: &dyn DeviceSession) -> bool {
    settings::is_ios_simulator(&session.device())
        && std::env::var_os("TETHER_SIM_FAST_TAPS").is_none_or(|value| value != "0")
}

fn hint(
    host: &ToolHost,
    refs: &RefOwner,
    device_id: &str,
    query: &ElementQuery,
) -> Option<(Point, String)> {
    ax_refs::lock(&host.ax_refs, refs)
        .get(device_id)?
        .tap_hint(query)
}

/// Only an identifier can use the native-only walk. For an exact button label
/// we still need the whole current screen to detect ambiguity. A stable frame
/// and live hit test can replace the second walk on that screen.
pub(super) async fn known_button(
    host: &ToolHost,
    refs: &RefOwner,
    session: &dyn DeviceSession,
    target: &TapTarget,
) -> Result<Option<(UiElement, bool)>, ToolFailure> {
    let TapTarget::Element(query @ (ElementQuery::Identifier(_) | ElementQuery::Label(_))) = target
    else {
        return Ok(None);
    };
    if !enabled(session) {
        return Ok(None);
    }
    let Some((point, role)) = hint(host, refs, &session.device().id, query) else {
        return Ok(None);
    };
    if ui::role_key(&role) != "button" {
        return Ok(None);
    }
    let look = Look::begin(session);
    let (tree, version) = if matches!(query, ElementQuery::Label(_)) {
        let Some(frame) = look.frame else {
            return Ok(None);
        };
        (unless_cancelled(session.ui_tree()).await??, Some(frame))
    } else {
        let Ok(Some(tree)) = unless_cancelled(session.native_tap_tree()).await? else {
            return Ok(None);
        };
        (tree, None)
    };
    let Ok(button) = resolve_clear_of_keyboard(query, &tree) else {
        return Ok(None);
    };
    if button.children.is_empty()
        && button.is_enabled
        && button.role == role
        && ui::exact_target(query, button)
        && button.center() == point
        && button.tap_point() == point
        && ui::matches(query, &tree).len() == 1
        && !ui::contains_web_content(&tree)
        && super::navigation::keyboard_top(&tree).is_none()
        && (version.is_none() || session.display_change_token() == version)
    {
        // Check the actual recipient after a rendering interval. Any change sends
        // the caller back to the ordinary moving-target and obstruction checks.
        pause(Duration::from_millis(18)).await?;
        if let Ok(Some(hit)) = unless_cancelled(session.hit_test(point)).await?
            && hit.identifier == button.identifier
            && hit.role == button.role
            && hit.label == button.label
            && hit.is_enabled
            && !ui::contains_web_content(&hit)
            && same_place(hit.frame, button.frame)
            && (version.is_none() || session.display_change_token() == version)
        {
            return Ok(Some((tree, true)));
        }
    }
    if version.is_some() {
        // An unsuccessful label check still produced the first full read. Reuse
        // only that starting position and require the regular second live walk.
        return super::exec::check_at_rest(session, query, tree, look)
            .await
            .map(Some);
    }
    Ok(None)
}

/// Where a ref's element is now and the part of the screen it shows in, from the app's own elements and a live hit test on it. `None`
/// when that does not prove it, for example for a web page or something covered: the caller
/// then reads the whole screen.
pub(super) async fn known_ref(
    host: &ToolHost,
    refs: &RefOwner,
    session: &dyn DeviceSession,
    id: u64,
) -> Result<Option<(UiElement, Rect, bool)>, ToolFailure> {
    if !enabled(session) || session.display_still_for().is_none_or(|s| s < SETTLED) {
        return Ok(None);
    }
    let Ok(Some(tree)) = unless_cancelled(session.native_tap_tree()).await? else {
        return Ok(None);
    };
    let target = ax_refs::lock(&host.ax_refs, refs)
        .get(&session.device().id)
        .and_then(|refs| refs.locate(id, &tree));
    let Some(target) = target else {
        return Ok(None);
    };
    if !target.is_enabled
        || super::navigation::keyboard_top(&tree).is_some()
        || ui::contains_web_content(target)
        || !super::targeting::is_under_finger(session, &tree, target).await?
    {
        return Ok(None);
    }
    let clip = ax_refs::clipped_elements(&tree)
        .find_map(|(element, clip)| std::ptr::eq(element, target).then_some(clip))
        .unwrap_or(tree.frame);
    Ok(Some((
        target.clone(),
        clip,
        ui::only_focused_field(&tree, target),
    )))
}

/// Whether live hit tests find the element where `tree` has it, at once and a moment after that
/// was read. A display that is drawing somewhere else then need not hold up a touch on it.
pub(super) async fn stays_put(
    session: &dyn DeviceSession,
    query: &ElementQuery,
    tree: &UiElement,
    read: Instant,
) -> Result<bool, ToolFailure> {
    let Ok(element) = resolve_clear_of_keyboard(query, tree) else {
        return Ok(false);
    };
    if !enabled(session) || !element.children.is_empty() || ui::contains_web_content(element) {
        return Ok(false);
    }
    for wait in [Duration::ZERO, MOVED] {
        pause(wait.saturating_sub(read.elapsed())).await?;
        match unless_cancelled(session.hit_test(element.center())).await? {
            Ok(Some(hit))
                if hit.identifier == element.identifier
                    && hit.role == element.role
                    && hit.label == element.label
                    && !ui::contains_web_content(&hit)
                    && same_place(hit.frame, element.frame) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

pub(super) struct Probe {
    point: Point,
    role: String,
}

impl Probe {
    /// Only an explicit positive predicate with a known location can be
    /// confirmed locally. Snapshots and diffs must come from the full tree.
    pub(super) async fn prepare(
        host: &ToolHost,
        refs: &RefOwner,
        session: &dyn DeviceSession,
        request: &ActionObservation,
    ) -> Result<Option<Self>, ToolFailure> {
        let Some(condition) = &request.wait else {
            return Ok(None);
        };
        let ElementQuery::All(selector) = &condition.query else {
            return Ok(None);
        };
        let Some(id) = selector.identifier.as_deref() else {
            return Ok(None);
        };
        if !enabled(session)
            || request.snapshot
            || request.diff
            || condition.gone
            || condition.timeout_ms < 250
            || (selector.label.is_none() && selector.value.is_none())
        {
            return Ok(None);
        }
        let Some((point, role)) = hint(
            host,
            refs,
            &session.device().id,
            &ElementQuery::Identifier(id.to_owned()),
        ) else {
            return Ok(None);
        };
        let probe = Self { point, role };
        let Ok(Ok(Some(before))) = unless_cancelled(tokio::time::timeout(
            Duration::from_millis(60),
            session.hit_test(point),
        ))
        .await?
        else {
            return Ok(None);
        };
        if !probe.same_leaf(&before, id) || selector.matches(&before) {
            return Ok(None);
        }
        Ok(Some(probe))
    }

    fn same_leaf(&self, node: &UiElement, id: &str) -> bool {
        node.identifier.as_deref() == Some(id)
            && node.role == self.role
            && node.frame.contains(self.point)
            && node.children.is_empty()
            && !ui::contains_web_content(node)
    }

    /// The point is a hint, never a source for output refs or a diff baseline.
    /// Two independent, identical live hits must show the new value. Charge all
    /// time spent here to the original wait and never repeat the gesture.
    pub(super) async fn confirm(
        &self,
        session: &dyn DeviceSession,
        condition: &WaitCondition,
        start: Instant,
    ) -> Result<bool, ToolFailure> {
        let ElementQuery::All(selector) = &condition.query else {
            return Ok(false);
        };
        let Some(id) = selector.identifier.as_deref() else {
            return Ok(false);
        };
        let deadline = start + Duration::from_millis(140);
        let mut previous = None;
        while Instant::now() < deadline {
            let Ok(Ok(Some(hit))) =
                unless_cancelled(timeout_at(deadline, session.hit_test(self.point))).await?
            else {
                return Ok(false);
            };
            if !self.same_leaf(&hit, id) {
                return Ok(false);
            }
            let matches = selector.matches(&hit);
            if matches && previous.as_ref() == Some(&hit) {
                return Ok(Instant::now() < deadline);
            }
            previous = matches.then_some(hit);
            let delay = Duration::from_millis(if matches { 17 } else { 8 });
            pause(delay.min(deadline.saturating_duration_since(Instant::now()))).await?;
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceRegistry;
    use crate::host::{ApprovalDecision, FixedApprovals, NoObserver};
    use std::sync::Arc;

    #[test]
    fn a_tap_hint_belongs_only_to_its_reader_until_a_refusal() {
        let host = ToolHost::new(
            DeviceRegistry::new(Vec::new()),
            Arc::new(FixedApprovals(ApprovalDecision::Deny)),
            Arc::new(NoObserver),
        );
        let owner = RefOwner::Lease("lease".into());
        let query = ElementQuery::Label("Continue".into());
        let tree = UiElement::new("Application", Rect::new(0., 0., 300., 600.)).children(vec![
            UiElement::new("Button", Rect::new(20., 50., 120., 40.)).label("Continue"),
        ]);
        ax_refs::lock(&host.ax_refs, &owner).snapshot("phone", tree, Default::default());
        assert!(hint(&host, &owner, "phone", &query).is_some());
        assert!(hint(&host, &RefOwner::Agents, "phone", &query).is_none());
        host.ax_refs.forget("phone", &owner);
        assert!(hint(&host, &owner, "phone", &query).is_none());
    }
}
