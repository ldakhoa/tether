//! A one-step intent may select an existing control. Only the normal tap path sends input.
use std::time::Duration;

use super::{ToolFailure, navigation, reach::Rest, session::unless_cancelled, targeting};
use crate::ax_refs::{RefElement, RefState, SnapshotFilter};
use crate::device::{DeviceSession, TapDecision, current_cancellation};
use crate::model::Point;
use crate::ui;

fn handoff(kind: &str, reason: &str) -> ToolFailure {
    ToolFailure::Failed(format!("handoff:{kind} No tap sent. {reason}"))
}

fn changed() -> ToolFailure {
    handoff(
        "refresh",
        "The screen changed. Inspect fresh refs and replan.",
    )
}

fn unclear() -> ToolFailure {
    handoff(
        "ask",
        "More than one control could match. Clarify the target.",
    )
}

#[derive(PartialEq)]
enum Route {
    Local,
    Jev,
}

async fn choose<'a>(
    session: &dyn DeviceSession,
    intent: &str,
    elements: &'a [RefElement],
    allow_remote: bool,
) -> Result<(&'a RefElement, Route), ToolFailure> {
    let goal = ui::fold(intent);
    let mut exact = elements.iter().filter(|e| {
        [&e.identifier, &e.label]
            .into_iter()
            .flatten()
            .any(|s| ui::fold(s.trim()) == goal)
    });
    if let Some(target) = exact.next() {
        if exact.next().is_some() {
            return Err(unclear());
        }
        if !target.enabled {
            return Err(handoff("wait", "The matching control is disabled."));
        }
        return Ok((target, Route::Local));
    }

    // Fleet credentials authorize local device work only. An app's
    // standalone choice setting must not expose another member's labels.
    if !allow_remote {
        return Err(handoff(
            "plan",
            "Use an exact label, identifier or ref for this device session.",
        ));
    }

    // Never forward fields, values, identifiers, geometry or the full tree. Never
    // truncate a crowded screen into a seemingly unambiguous list.
    let buttons: Vec<_> = elements
        .iter()
        .filter(|e| ui::role_key(&e.role) == "button")
        .filter_map(|e| Some((e, e.label.as_deref()?.trim())))
        .filter(|(_, s)| !s.is_empty())
        .collect();
    if buttons.is_empty()
        || buttons.len() > 32
        || buttons
            .iter()
            .any(|(_, s)| s.chars().count() > 80 || s.chars().any(char::is_control))
    {
        return Err(handoff(
            "plan",
            "Inspect fresh refs and choose a target locally.",
        ));
    }
    let labels: Vec<_> = buttons.iter().map(|(_, s)| s.to_string()).collect();
    let decision = unless_cancelled(tokio::time::timeout(
        Duration::from_secs(6),
        session.choose_tap(intent, &labels),
    ))
    .await?
    .unwrap_or(TapDecision::Unavailable);
    let index = match decision {
        TapDecision::Choose(i) => i as usize,
        TapDecision::Ask => return Err(unclear()),
        TapDecision::Wait => {
            return Err(handoff(
                "wait",
                "No matching button yet. Inspect the UI or wait for a known condition.",
            ));
        }
        TapDecision::Plan => {
            return Err(handoff(
                "plan",
                "Plan the steps in the client using fresh refs.",
            ));
        }
        TapDecision::Disabled => {
            return Err(handoff(
                "plan",
                "Remote decisions are disabled for this app. Use a selector or ref.",
            ));
        }
        TapDecision::RateLimited => {
            return Err(handoff(
                "plan",
                "Decision service rate limited. Use a selector or ref.",
            ));
        }
        TapDecision::Unavailable => {
            return Err(handoff(
                "plan",
                "Decision service unavailable. Use a selector or ref.",
            ));
        }
    };
    let Some(&(target, label)) = buttons.get(index) else {
        return Err(handoff("plan", "Invalid decision. Inspect the UI."));
    };
    if !target.enabled {
        return Err(handoff("wait", "The selected button is disabled."));
    }
    if labels
        .iter()
        .filter(|s| ui::fold(s) == ui::fold(label))
        .count()
        != 1
    {
        return Err(unclear());
    }
    Ok((target, Route::Jev))
}

pub(super) async fn resolve(
    session: &dyn DeviceSession,
    intent: &str,
    allow_remote: bool,
) -> Result<(Point, String, String, bool), ToolFailure> {
    let tree = unless_cancelled(session.ui_tree()).await??;
    // These internal refs must never displace the caller's last snapshot or diff.
    let mut refs = RefState::default();
    let snapshot = refs.snapshot(
        tree.clone(),
        SnapshotFilter {
            interactive_only: true,
            include_offscreen: false,
        },
    );
    let (target, route) = choose(session, intent, &snapshot.elements, allow_remote).await?;
    let id = refs.check(&target.reference).map_err(|_| changed())?;
    if route == Route::Jev && unless_cancelled(session.ui_tree()).await?? != tree {
        return Err(changed());
    }
    let target = refs.resolve(id, &tree).map_err(|_| changed())?;
    let element = target.element;
    let wanted = element.tap_point();
    if navigation::keyboard_top(&tree).is_some_and(|top| wanted.y >= top) {
        return Err(handoff(
            "refresh",
            "Hide the keyboard and inspect fresh refs.",
        ));
    }
    targeting::check_bar(&tree, element, wanted)?;
    // Reachable points are confirmed against a second full tree and hit.
    let (point, verified) =
        super::reach::touch(session, element, target.clip, wanted, Rest::Unmoved).await?;
    targeting::check_point(session, &tree, element, point).await?;
    if current_cancellation().is_some_and(|token| token.is_cancelled()) {
        return Err(ToolFailure::Cancelled);
    }
    let note = match route {
        Route::Local => " Route: local.",
        Route::Jev => " Route: Jev.",
    };
    let note = format!("{note}{}", targeting::bar_note(&tree, element, point));
    Ok((point, ui::display_name(element), note, verified))
}
