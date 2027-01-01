//! One state change at most. A new observation after dispatch can only verify the result.

use super::condition::Checked;
use super::selector::Control;
use super::{Driver, Evidence, Problem, Runner, Tool, reach};
use serde_json::json;
use std::time::Duration;

const UNCERTAIN: &str = "The switch may have been pressed. Check its state before continuing.";
const NOT_SETTLED: &str = "The switch did not settle before the wait ended.";

impl<D: Driver> Runner<'_, D> {
    pub(super) fn set_checked(
        &mut self,
        state: &Checked,
        evidence: &mut Evidence,
    ) -> Result<(), Problem> {
        #[cfg(feature = "testing")]
        use crate::testing::switch_clock::{now, sleep};
        #[cfg(not(feature = "testing"))]
        let (now, sleep) = (std::time::Instant::now, std::thread::sleep);
        let retry = |deadline| super::retry_with(deadline, now, sleep);
        let deadline = now() + state.selector.timeout(self.within);
        let mut first: Option<Control> = None;
        let mut previous = None;
        evidence.state_change = Some("refused");
        loop {
            let snapshot = self.snapshot()?;
            // The read itself can outlive the replay, even when no press is needed.
            if self.driver.cancelled() {
                return Err(Problem::environment("Replay cancelled."));
            }
            if !snapshot.checked_tap {
                return Err(Problem::environment(
                    "This host cannot guard a switch press. Update the host before replaying.",
                ));
            }
            if let Some(item) = state.read(&snapshot, &mut first)? {
                if !reach::switch_role(&item.role)
                    || crate::ax_refs::ref_number(&item.reference).is_none()
                    || snapshot.elements.iter().any(|other| {
                        !std::ptr::eq(other, item) && other.reference == item.reference
                    })
                {
                    return Err(Problem::environment(
                        "Expected a switch or checkbox with a current ref.",
                    ));
                }
                if !item.enabled {
                    return Err(Problem::product(reach::DISABLED));
                }
                if item.checked == previous && now() < deadline {
                    if item.checked == Some(state.expected) {
                        evidence.state_change = Some("already_satisfied");
                        return Ok(());
                    }
                    // Leave room for the confirming observations even on an immediate reply.
                    if deadline.saturating_duration_since(now()) <= Duration::from_millis(200) {
                        return Err(Problem::product(
                            "Too little time to confirm a switch press. No touch was sent.",
                        ));
                    }
                    if self.driver.cancelled() {
                        return Err(Problem::environment("Replay cancelled."));
                    }
                    let args = json!({"ref": item.reference, "if_checked": !state.expected});
                    let reply = match self.call(Tool::Tap, args) {
                        Ok(reply) => reply,
                        Err(problem) if problem.before_touch => return Err(problem),
                        Err(_) => {
                            evidence.state_change = Some("uncertain");
                            evidence.message = Some(UNCERTAIN);
                            return Err(Problem::environment(UNCERTAIN));
                        }
                    };
                    evidence.state_change = Some("uncertain");
                    evidence.message = Some(UNCERTAIN);
                    let receipt =
                        reach::receipt(&reply).ok_or_else(|| Problem::environment(UNCERTAIN))?;
                    evidence.reach = Some("verified");
                    if let Some(point) = receipt["point"].as_array().filter(|p| p.len() == 2) {
                        self.driver
                            .touched(&snapshot, &json!({"x":point[0], "y":point[1]}));
                    }
                    break;
                }
                previous = item.checked;
            } else {
                previous = None;
            }
            if !retry(deadline) {
                return Err(Problem::product(NOT_SETTLED));
            }
        }

        // Keep the pre-press identity and deadline. No code below can send another press.
        let mut matched = false;
        while now() < deadline {
            // A refusal while reading cannot prove that the earlier press was never sent.
            let snapshot = match self.snapshot() {
                Ok(snapshot) => snapshot,
                Err(problem) if problem.kind == "environment" => return Err(problem),
                Err(_) => break,
            };
            let item = state.read(&snapshot, &mut first)?;
            if self.driver.cancelled() || now() >= deadline {
                break;
            }
            let wanted = state.test(item).is_ok();
            if wanted && matched {
                evidence.state_change = Some("changed");
                evidence.message = None;
                evidence.effect = Some("confirmed");
                return Ok(());
            }
            matched = wanted;
            if !retry(deadline) {
                if item.is_some() && !wanted && !self.driver.cancelled() {
                    evidence.state_change = Some("failed");
                    evidence.effect = Some("failed");
                    evidence.message = Some("The switch did not reach the requested state.");
                    return Err(Problem::product(
                        "The switch did not reach the requested state.",
                    ));
                }
                break;
            }
        }
        Err(Problem::environment(UNCERTAIN))
    }
}
