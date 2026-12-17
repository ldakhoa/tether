use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use crate::tools::Tool;
use serde_json::{Value, json};
use tether_reach::{Answer, Frame, Outcome, Target};

use super::selector::Element;
use super::{Driver, Evidence, Problem, Runner, Selector, Snapshot};

#[derive(PartialEq)]
enum Arrival {
    Clear,
    Cut(String, Frame),
    Covered,
    Missing,
    Stale,
}

fn cut(frame: Frame, visible: Frame, snapshot: &Snapshot, direction: &str) -> bool {
    match direction {
        "up" => frame.y <= 0.0 || frame.y + 0.5 < visible.y,
        "left" => frame.x <= 0.0 || frame.x + 0.5 < visible.x,
        "right" => {
            frame.x + frame.width >= snapshot.screen.width
                || frame.x + frame.width > visible.x + visible.width + 0.5
        }
        _ => {
            frame.y + frame.height >= snapshot.screen.height
                || frame.y + frame.height > visible.y + visible.height + 0.5
        }
    }
}

fn centre_target(selector: &Selector, element: &Element, frame: Frame) -> Option<Target> {
    let identifier = element
        .identifier
        .clone()
        .filter(|name| !name.trim().is_empty());
    let label = element
        .label
        .as_ref()
        .filter(|name| {
            (identifier.is_none() || selector.matched_label(element)) && !name.trim().is_empty()
        })
        .cloned();
    if identifier.is_none() && label.is_none() {
        return None;
    }
    Some(Target {
        role: element.role.clone(),
        identifier,
        label,
        raw_role: None,
        frame,
        centre_only: true,
    })
}

type Slot = (i64, i64, String);
type Contents<'row> = (
    Option<&'row str>,
    Option<&'row str>,
    Option<&'row str>,
    bool,
);

fn layout(snapshot: &Snapshot) -> BTreeMap<Slot, Vec<Contents<'_>>> {
    let mut positions = BTreeMap::<_, Vec<_>>::new();
    for row in &snapshot.elements {
        let (left, top) = row
            .frame
            .map_or((row.center.horizontal, row.center.vertical), |frame| {
                (frame.x, frame.y)
            });
        let slot = (left.round() as i64, top.round() as i64, row.role.clone());
        positions.entry(slot).or_default().push((
            row.identifier.as_deref(),
            row.label.as_deref(),
            row.value.as_deref(),
            row.enabled,
        ));
    }
    positions
}

fn changes(before: &Snapshot, after: &Snapshot) -> Option<BTreeSet<Slot>> {
    if before.screen.width != after.screen.width || before.screen.height != after.screen.height {
        return None;
    }
    let earlier = layout(before);
    let later = layout(after);
    if earlier.len() != later.len() {
        return None;
    }
    let mut changed = BTreeSet::new();
    for (slot, contents) in earlier {
        let current = later.get(&slot)?;
        if current.len() != contents.len() {
            return None;
        }
        if *current != contents {
            changed.insert(slot);
        }
    }
    Some(changed)
}

impl<Control: Driver> Runner<'_, Control> {
    fn search_read(
        &mut self,
        selector: &Selector,
        direction: &str,
        deadline: Instant,
    ) -> Result<(Snapshot, Arrival), Problem> {
        for _ in 0..2 {
            let snapshot = self.snapshot()?;
            let found = self.arrival(selector, &snapshot, direction, deadline)?;
            if Instant::now() >= deadline {
                return Err(Problem::product(
                    "scroll timed out while checking the element",
                ));
            }
            if found != Arrival::Stale {
                return Ok((snapshot, found));
            }
        }
        Err(Problem::environment(
            "could not identify the scroll target at its reported position",
        ))
    }

    fn arrival(
        &mut self,
        selector: &Selector,
        snapshot: &Snapshot,
        direction: &str,
        deadline: Instant,
    ) -> Result<Arrival, Problem> {
        let mut arrival = Arrival::Missing;
        for element in selector.matches(snapshot) {
            let Some(frame) = element.frame else {
                if snapshot.scroll_search {
                    return Err(Problem::environment("missing element frame during scroll"));
                }
                return Ok(Arrival::Clear);
            };
            let mut visible = element.visible_frame.unwrap_or(frame);
            if snapshot.scroll_search
                && element.enabled
                && let Some(target) = centre_target(selector, element, frame)
            {
                if Instant::now() >= deadline {
                    break;
                }
                let result = self.call(Tool::DescribeUi, json!({"reach":[target]}))?;
                let invalid = || Problem::environment("invalid touch check during scroll");
                let answer: Answer = serde_json::from_str(&result).map_err(|_| invalid())?;
                let [check] = answer.results.as_slice() else {
                    return Err(invalid());
                };
                if !check.valid() {
                    return Err(invalid());
                }
                match check {
                    Outcome::Reachable {
                        at_centre: true,
                        point,
                        frame: clipped,
                    } if (point[0] - element.center.horizontal).abs() < 0.5
                        && (point[1] - element.center.vertical).abs() < 0.5 =>
                    {
                        visible = *clipped
                    }
                    Outcome::Unknown { reason } if reason == tether_reach::UNSUPPORTED => (),
                    Outcome::Missing { .. } => {
                        arrival = Arrival::Stale;
                        continue;
                    }
                    Outcome::Offscreen => continue,
                    Outcome::Occluded { .. }
                    | Outcome::Reachable {
                        at_centre: false, ..
                    } => {
                        if arrival == Arrival::Missing {
                            arrival = Arrival::Covered;
                        }
                        continue;
                    }
                    Outcome::Unknown { .. } => {
                        return Err(Problem::environment(
                            "could not verify the centre of the scroll target",
                        ));
                    }
                    _ => return Err(invalid()),
                }
            }
            if !cut(frame, visible, snapshot, direction) {
                return Ok(Arrival::Clear);
            }
            if !matches!(arrival, Arrival::Cut(..) | Arrival::Stale) {
                let name = element
                    .identifier
                    .as_ref()
                    .or(element.label.as_ref())
                    .unwrap_or(&element.role);
                arrival = Arrival::Cut(name.clone(), frame);
            }
        }
        Ok(arrival)
    }

    fn search_drag(&mut self, args: &Value, evidence: &mut Evidence) -> Result<(), Problem> {
        let settle = json!({"timeout_ms":1000});
        if Control::CAN_BATCH {
            self.call(
                Tool::Batch,
                json!({"steps":[
                    {"tool":"scroll", "arguments":args},
                    {"tool":"settle", "arguments":settle}
                ]}),
            )?;
        } else {
            self.call(Tool::Scroll, args.clone())?;
        }
        evidence.reach = Some("delivered");
        self.driver.scrolled(args);
        if !Control::CAN_BATCH {
            self.call(Tool::Settle, settle)?;
        }
        Ok(())
    }

    fn after_drag(
        &mut self,
        previous: &Snapshot,
        selector: &Selector,
        direction: &str,
        deadline: Instant,
    ) -> Result<(Snapshot, Arrival, bool), Problem> {
        let (mut current, mut found) = self.search_read(selector, direction, deadline)?;
        let Some(changed) = changes(previous, &current) else {
            return Ok((current, found, true));
        };
        if changed.is_empty() {
            return Ok((current, found, false));
        }
        for _ in 0..2 {
            if found == Arrival::Clear {
                break;
            }
            let next = Instant::now() + Duration::from_secs(1);
            self.wait_until(next.min(deadline))?;
            if Instant::now() >= deadline {
                break;
            }
            let (later, latest) = self.search_read(selector, direction, deadline)?;
            let repeated = changes(&current, &later).as_ref() == Some(&changed);
            current = later;
            found = latest;
            if !repeated {
                return Ok((current, found, true));
            }
        }
        Ok((current, found, false))
    }

    pub(super) fn scroll_until(
        &mut self,
        args: &Value,
        selector: &Selector,
        evidence: &mut Evidence,
    ) -> Result<(), Problem> {
        let deadline = Instant::now() + selector.timeout(self.within.max(Duration::from_secs(60)));
        let direction = args["direction"].as_str().unwrap_or("down");
        let (mut previous, mut arrival) = self.search_read(selector, direction, deadline)?;
        let mut stalled = 0;
        let mut fixed = 0;
        loop {
            if arrival == Arrival::Clear
                || (matches!(arrival, Arrival::Cut(..))
                    && (stalled >= 3 || (fixed >= 2 && stalled < 2)))
            {
                return Ok(());
            }
            if stalled >= 3 || Instant::now() >= deadline {
                return Err(Problem::product(match arrival {
                    Arrival::Covered => "scroll ended with the centre of the element still covered",
                    Arrival::Cut(..) => "scroll timed out before the element was fully in view",
                    _ => "scroll ended without finding the element",
                }));
            }
            let mut gesture = args.clone();
            if previous.scroll_search && stalled < 2 {
                gesture["stop_before_lift"] = json!(true);
            } else {
                gesture.as_object_mut().unwrap().remove("stop_before_lift");
            }
            self.search_drag(&gesture, evidence)?;
            let (current, found, moved) =
                self.after_drag(&previous, selector, direction, deadline)?;
            stalled = if moved { 0 } else { stalled + 1 };
            fixed = if matches!(found, Arrival::Cut(..)) && found == arrival {
                fixed + 1
            } else {
                0
            };
            previous = current;
            arrival = found;
        }
    }
}
