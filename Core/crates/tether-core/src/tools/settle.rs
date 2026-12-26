//! Wait for a quiet display and publish the final accessibility diff.
//!
//! The UI is quiet when two reads in a row give the same tree and no frame was drawn between
//! them, the second one after the display has been still for [`QUIET_INTERVAL`]. A screen that
//! keeps redrawing text, such as a price ticker or a clock, never gets there, so an opt-in mode
//! accepts a stable layout for [`LAYOUT_QUIET`] over at least three reads with repeated changes to
//! a passive text leaf. Gestures keep strict semantics.

use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use tokio::time::{Instant, timeout_at};

use super::session::unless_cancelled;
use super::{ToolFailure, ToolHost};
use crate::ax_refs::{self, UiDiff};
use crate::device::{DeviceSession, pause_until};
use crate::model::UiElement;

pub const DEFAULT_TIMEOUT_MS: u64 = 3_000;
pub const MAX_TIMEOUT_MS: i64 = 30_000;
const QUIET_INTERVAL: Duration = Duration::from_millis(250);
/// How long the layout must hold still while text keeps changing.
const LAYOUT_QUIET: Duration = Duration::from_millis(600);
/// Reads in a row with the same layout before text changes alone count as quiet. Three, so a
/// tree that lags behind a moving picture for one read does not end the wait.
const LAYOUT_READS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettleOptions {
    pub timeout_ms: u64,
    pub json: bool,
    pub allow_changing_text: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Reason {
    FramesQuiet,
    AxQuiet,
    /// Elements stay in place but their text keeps changing.
    LayoutQuiet,
    Timeout,
}

impl Reason {
    fn text(self) -> &'static str {
        match self {
            Self::FramesQuiet => "Settled (frames-quiet)",
            Self::AxQuiet => "Settled (ax-quiet)",
            Self::LayoutQuiet => "Settled (layout-quiet, changing text allowed)",
            Self::Timeout => "Timed out",
        }
    }
}

#[derive(Serialize)]
struct Status {
    settled: bool,
    waited_ms: u64,
    reason: Reason,
}

#[derive(Serialize)]
pub(super) struct Settled {
    #[serde(flatten)]
    status: Status,
    diff: UiDiff,
    /// The last tree read, for a caller that returns the screen instead of the diff.
    #[serde(skip)]
    tree: Option<UiElement>,
}

impl Settled {
    pub fn take_tree(&mut self) -> Option<UiElement> {
        self.tree.take()
    }

    /// The gesture's result with the settled screen (`snapshot`) in place of the diff.
    pub(super) fn render_with_ui(
        &self,
        json: bool,
        action: &str,
        snapshot: &ax_refs::Snapshot,
    ) -> String {
        let _span = crate::trace::span("serialization");
        if json {
            return json!({"action": action, "settle": self.status, "ui": snapshot}).to_string();
        }
        // Beside a screen the status is one more field of the reply, named as in the JSON.
        format!(
            "{action}\nsettle={{\"reason\": {}, \"settled\": {}, \"waited_ms\": {}}}\n{}",
            json!(self.status.reason),
            self.status.settled,
            self.status.waited_ms,
            snapshot.text()
        )
    }

    pub fn render(&self, json: bool, gesture: Option<&str>) -> String {
        let _span = crate::trace::span("serialization");
        if json {
            return match gesture {
                Some(action) => json!({
                    "action": action, "settle": self.status, "diff": self.diff,
                }),
                None => json!(self),
            }
            .to_string();
        }
        let state = self.status.reason.text();
        let prefix = gesture.map_or_else(String::new, |action| format!("{action}\n"));
        format!(
            "{prefix}{state} after {} ms.\n{}",
            self.status.waited_ms,
            self.diff.text()
        )
    }
}

pub(super) async fn run(
    host: &ToolHost,
    refs: &ax_refs::RefOwner,
    device_id: &str,
    session: &dyn DeviceSession,
    timeout_ms: u64,
    allow_changing_text: bool,
) -> Result<Settled, ToolFailure> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(timeout_ms);
    let mut last: Option<(UiElement, Option<u64>)> = None;
    // When the current run of reads with an unchanged layout began, and how many reads it has.
    let mut layout_run: Option<TextRun> = None;
    let mut previous_at = started;
    let reason = loop {
        let read = unless_cancelled(timeout_at(deadline, session.ui_tree())).await?;
        let Ok(tree) = read else {
            break Reason::Timeout;
        };
        let tree = tree?;
        let token = session.display_change_token();
        let quiet = last.as_ref().is_some_and(|(previous, previous_token)| {
            *previous == tree && *previous_token == token
        });
        layout_run = if !allow_changing_text || quiet {
            None
        } else {
            last.as_ref()
                .and_then(|(previous, _)| TextRun::next(layout_run, previous, previous_at, &tree))
        };
        previous_at = Instant::now();
        let layout_quiet = layout_run.as_ref().is_some_and(|run| {
            run.changes + 1 >= LAYOUT_READS && run.since.elapsed() >= LAYOUT_QUIET
        });
        if let Some(state) = ax_refs::lock(&host.ax_refs, refs).get_mut(device_id) {
            state.track(&tree);
        }
        last = Some((tree, token));
        if Instant::now() >= deadline {
            break Reason::Timeout;
        }
        if quiet {
            break if token.is_some() {
                Reason::FramesQuiet
            } else {
                Reason::AxQuiet
            };
        }
        if layout_quiet {
            break Reason::LayoutQuiet;
        }
        // The time the display has already been still counts. One that cannot tell gets all of it.
        let left = QUIET_INTERVAL.saturating_sub(session.display_still_for().unwrap_or_default());
        let rested = (Instant::now() + left).min(deadline);
        crate::trace::during("waiting", pause_until(rested)).await?;
        if Instant::now() >= deadline {
            break Reason::Timeout;
        }
    };
    let waited_ms = started.elapsed().as_millis() as u64;
    let tree = last.map(|(tree, _)| tree);
    let diff = tree.as_ref().map_or_else(UiDiff::default, |tree| {
        ax_refs::lock(&host.ax_refs, refs).diff(device_id, tree.clone())
    });
    Ok(Settled {
        status: Status {
            settled: reason != Reason::Timeout,
            waited_ms,
            reason,
        },
        diff,
        tree,
    })
}

/// Track one changing, non-interactive text leaf.
/// This is a layout observation and cannot prove that later work has completed.
struct TextRun {
    anchor: UiElement,
    since: Instant,
    leaf: usize,
    changes: u32,
}

impl TextRun {
    fn next(
        current: Option<Self>,
        last: &UiElement,
        at: Instant,
        tree: &UiElement,
    ) -> Option<Self> {
        let mut changed = None;
        let mut position = 0;
        let anchor = current.as_ref().map_or(last, |run| &run.anchor);
        if !compatible(anchor, last, tree, &mut position, &mut changed, false) {
            return None;
        }
        let leaf = changed?;
        match current {
            Some(mut run) if run.leaf == leaf => {
                run.changes += 1;
                Some(run)
            }
            _ => Some(Self {
                anchor: last.clone(),
                since: at,
                leaf,
                changes: 1,
            }),
        }
    }
}

fn compatible(
    anchor: &UiElement,
    a: &UiElement,
    b: &UiElement,
    index: &mut usize,
    change: &mut Option<usize>,
    parent_is_action: bool,
) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() < 0.5;
    let role = crate::ui::role_key(&b.role);
    if matches!(
        role.as_str(),
        "webview" | "webarea" | "wkwebview" | "webkitwebview"
    ) || a.role != b.role
        || a.identifier != b.identifier
        || a.is_enabled != b.is_enabled
        || a.traits != b.traits
        || a.hint != b.hint
        || a.children.len() != b.children.len()
        || anchor.children.len() != b.children.len()
        || !near(anchor.frame.y, b.frame.y)
        || !near(anchor.frame.height, b.frame.height)
        || !near(a.frame.y, b.frame.y)
        || !near(a.frame.height, b.frame.height)
    {
        return false;
    }
    *index += 1;
    let action = parent_is_action || crate::ui::is_interactive(b);
    let text_changed = a.label != b.label || a.value != b.value;
    if text_changed {
        if action
            || !b.children.is_empty()
            || !matches!(role.as_str(), "statictext" | "textview" | "text")
            || change.replace(*index).is_some()
        {
            return false;
        }
        // Allow a growing text box with an anchored left/center/right edge.
        if ![0.0, 0.5, 1.0].into_iter().any(|k| {
            near(
                anchor.frame.x + k * anchor.frame.width,
                b.frame.x + k * b.frame.width,
            ) && near(a.frame.x + k * a.frame.width, b.frame.x + k * b.frame.width)
        }) {
            return false;
        }
    } else if !near(a.frame.x, b.frame.x)
        || !near(a.frame.width, b.frame.width)
        || !near(anchor.frame.x, b.frame.x)
        || !near(anchor.frame.width, b.frame.width)
    {
        return false;
    }
    anchor
        .children
        .iter()
        .zip(&a.children)
        .zip(&b.children)
        .all(|((fixed, old), new)| compatible(fixed, old, new, index, change, action))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceRegistry;
    use crate::host::{FixedApprovals, NoObserver};
    use crate::model::{Capabilities, DeviceDescriptor, DeviceResult};
    use std::sync::Arc;

    struct StalledTree;

    #[async_trait::async_trait]
    impl DeviceSession for StalledTree {
        fn device(&self) -> DeviceDescriptor {
            unreachable!("settle only reads the tree and display token")
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn ui_tree(&self) -> DeviceResult<UiElement> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn deadline_bounds_a_stalled_tree_read() {
        let host = ToolHost::new(
            DeviceRegistry::new(Vec::new()),
            Arc::new(FixedApprovals(crate::host::ApprovalDecision::Deny)),
            Arc::new(NoObserver),
        );
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            run(
                &host,
                &ax_refs::RefOwner::Agents,
                "test-device",
                &StalledTree,
                10,
                false,
            ),
        )
        .await
        .expect("settle must bound the tree read")
        .unwrap();
        assert!(!result.status.settled);
        assert_eq!(result.status.reason, Reason::Timeout);
        assert_eq!(
            json!(result.diff),
            json!({"added": [], "removed": [], "changed": []})
        );
    }
}
