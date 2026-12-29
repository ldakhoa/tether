//! Conditions on batch steps: `when` (run the step only if an element condition holds) and
//! `repeat_until` (run it again until one holds). Both are judged on live reads of the device's
//! tree, never on a tree kept from earlier, and a step is never sent again unless a fresh read
//! shows that the previous run changed the screen and the screen has come to rest.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::ToolFailure;
use super::ToolHost;
use super::call::{ScreenRequest, WaitCondition};
use super::session::unless_cancelled;
use crate::ax_refs::{self, SnapshotFilter};
use crate::device::{DeviceSession, pause};
use crate::model::{DeviceDescriptor, UiElement};
use crate::ui;
use crate::upright::UprightSession;

/// The pause between reads while a `when` condition with a timeout is waited for.
const WHEN_PAUSE: Duration = Duration::from_millis(250);
/// The pause between reads after a repeated run.
const AFTER_RUN_PAUSE: Duration = Duration::from_millis(120);
/// How long a run may leave the tree as it was before it is taken to have done nothing. Taps
/// often start their animation a frame or two after the finger lifts.
const NO_CHANGE_WINDOW: Duration = Duration::from_millis(600);
/// How long the screen may keep changing after a run before the batch stops instead of running
/// the step again.
const REST_LIMIT: Duration = Duration::from_secs(3);

/// The device's session, as the executor sees it (upright when the device is turned), so the
/// frames read here match the ones a step acts on.
pub(super) async fn live_session(
    host: &ToolHost,
    device: &DeviceDescriptor,
) -> Result<Arc<dyn DeviceSession>, ToolFailure> {
    Ok(UprightSession::wrap(host.registry.session(&device.id).await?).await)
}

pub(super) async fn read(session: &dyn DeviceSession) -> Result<UiElement, ToolFailure> {
    Ok(unless_cancelled(session.ui_tree()).await??)
}

/// A live read of the screen, and how much people had used the device before it: see
/// [`super::person_input`].
pub(super) struct Screen {
    pub(super) tree: UiElement,
    pub(super) person_input: u64,
}

pub(super) async fn read_screen(
    host: &ToolHost,
    session: &dyn DeviceSession,
) -> Result<Screen, ToolFailure> {
    let person_input = host.person_input.count(session);
    let tree = read(session).await?;
    Ok(Screen { tree, person_input })
}

/// Whether `condition` holds on `tree`: a matching element is there, or with `gone` none is.
pub(super) fn holds(condition: &WaitCondition, tree: &UiElement) -> bool {
    ui::matches(&condition.query, tree).is_empty() == condition.gone
}

/// The condition in words: "an element with label "Allow" is on screen".
pub(super) fn describe(condition: &WaitCondition) -> String {
    let what = condition.query.description();
    if condition.gone {
        format!("no element with {what} is on screen")
    } else {
        format!("an element with {what} is on screen")
    }
}

/// Why the condition does not hold: "no element with label "Allow" is on screen".
pub(super) fn describe_unmet(condition: &WaitCondition) -> String {
    let what = condition.query.description();
    if condition.gone {
        format!("an element with {what} is still on screen")
    } else {
        format!("no element with {what} is on screen")
    }
}

/// Judges a `when` condition on live reads, waiting up to its `timeout_ms` for it to hold.
/// Returns whether it held and the last read, which is the screen as it is now.
pub(super) async fn judge(
    host: &ToolHost,
    session: &dyn DeviceSession,
    condition: &WaitCondition,
) -> Result<(bool, Screen), ToolFailure> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(condition.timeout_ms);
    loop {
        let screen = read_screen(host, session).await?;
        if holds(condition, &screen.tree) {
            return Ok((true, screen));
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok((false, screen));
        }
        pause(WHEN_PAUSE.min(deadline - now)).await?;
    }
}

/// What the screen did after one run of a repeated step.
pub(super) enum AfterRun {
    /// The condition holds on this read.
    Met(Screen),
    /// The tree changed and has come to rest without the condition holding: the step may run
    /// again, judged from this tree.
    Changed(Screen),
    /// The tree on this read is still the one read before the run.
    Unchanged(Screen),
}

/// Reads the screen after a run until the condition holds, or the tree has changed and two reads
/// in a row agree (at rest), or [`NO_CHANGE_WINDOW`] has passed with the tree as it was before.
pub(super) async fn after_run(
    host: &ToolHost,
    session: &dyn DeviceSession,
    before: &UiElement,
    condition: &WaitCondition,
    run: usize,
) -> Result<AfterRun, ToolFailure> {
    let start = tokio::time::Instant::now();
    let mut previous: Option<UiElement> = None;
    loop {
        let screen = read_screen(host, session).await?;
        if holds(condition, &screen.tree) {
            return Ok(AfterRun::Met(screen));
        }
        if &screen.tree == before {
            if start.elapsed() >= NO_CHANGE_WINDOW {
                return Ok(AfterRun::Unchanged(screen));
            }
        } else if previous.as_ref() == Some(&screen.tree) {
            return Ok(AfterRun::Changed(screen));
        }
        if start.elapsed() >= REST_LIMIT {
            return Err(ToolFailure::Failed(format!(
                "The screen kept changing for {} s after run {run}, so the step was not sent again. Inspect the current UI.",
                REST_LIMIT.as_secs()
            )));
        }
        previous = Some(screen.tree);
        pause(AFTER_RUN_PAUSE).await?;
    }
}

/// What a batch with `return_ui` returns when its last step did not produce the screen
/// itself (it was skipped, or repeated, or stopped the batch): what happened, `action`, and a
/// fresh ref snapshot of `tree`, the live read that decided it.
pub(super) fn final_screen(
    host: &ToolHost,
    refs: &ax_refs::RefOwner,
    device_id: &str,
    tree: UiElement,
    screen: ScreenRequest,
    action: &str,
    skipped: bool,
) -> String {
    let snapshot = ax_refs::lock(&host.ax_refs, refs).snapshot(
        device_id,
        tree,
        SnapshotFilter {
            interactive_only: screen.interactive_only,
            include_offscreen: false,
        },
    );
    if !screen.json {
        let skipped = if skipped { "skipped=true\n" } else { "" };
        return format!("{action}\n{skipped}{}", snapshot.text());
    }
    let mut result = json!({"action": action, "ui": snapshot});
    if skipped {
        result["skipped"] = json!(true);
    }
    result.to_string()
}
