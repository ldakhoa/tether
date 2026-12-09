//! Wait for a quiet display and publish the final accessibility diff.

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettleOptions {
    pub timeout_ms: u64,
    pub json: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Reason {
    FramesQuiet,
    AxQuiet,
    Timeout,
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
}

impl Settled {
    pub fn render(&self, json: bool, gesture: Option<&str>) -> String {
        if json {
            return match gesture {
                Some(action) => json!({
                    "action": action, "settle": self.status, "diff": self.diff,
                }),
                None => json!(self),
            }
            .to_string();
        }
        let state = match self.status.reason {
            Reason::FramesQuiet => "Settled (frames-quiet)",
            Reason::AxQuiet => "Settled (ax-quiet)",
            Reason::Timeout => "Timed out",
        };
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
    device_id: &str,
    session: &dyn DeviceSession,
    timeout_ms: u64,
) -> Result<Settled, ToolFailure> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(timeout_ms);
    let mut last: Option<(UiElement, Option<u64>)> = None;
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
        if let Some(state) = ax_refs::lock(&host.ax_refs).get_mut(device_id) {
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
        pause_until((Instant::now() + QUIET_INTERVAL).min(deadline)).await?;
        if Instant::now() >= deadline {
            break Reason::Timeout;
        }
    };
    let waited_ms = started.elapsed().as_millis() as u64;
    let diff = last.map_or_else(UiDiff::default, |(tree, _)| {
        ax_refs::lock(&host.ax_refs)
            .entry(device_id.to_owned())
            .or_default()
            .diff(tree)
    });
    Ok(Settled {
        status: Status {
            settled: reason != Reason::Timeout,
            waited_ms,
            reason,
        },
        diff,
    })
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
            run(&host, "test-device", &StalledTree, 10),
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
