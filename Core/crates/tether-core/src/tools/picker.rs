//! Bounded, verified wheel adjustment. A ref selects the initial wheel only.
//! Its own value changes during the gesture, so check its identity at each hit
//! and publish only a new, complete tree at the end.
use std::collections::HashSet;
use std::time::Duration;

use super::call::{ParsedCall, TapTarget};
use super::exec::Executor;
use super::session::unless_cancelled;
use super::{ToolFailure, ToolOutput, targeting};
use crate::device::{DeviceSession, pause};
use crate::model::{Point, UiElement};
use crate::ui::role_key;

fn integer(text: &str) -> Option<i64> {
    text.split_whitespace().next()?.parse().ok()
}

fn matches(value: &str, wanted: &str) -> bool {
    value.trim().eq_ignore_ascii_case(wanted)
        || wanted
            .parse::<i64>()
            .is_ok_and(|n| integer(value) == Some(n))
}

fn direction(value: &str, wanted: &str) -> Option<bool> {
    if (value.eq_ignore_ascii_case("am") || value.eq_ignore_ascii_case("pm"))
        && (wanted.eq_ignore_ascii_case("am") || wanted.eq_ignore_ascii_case("pm"))
    {
        return Some(wanted.eq_ignore_ascii_case("pm"));
    }
    Some(integer(wanted)? > integer(value)?)
}

fn same_wheel(wheel: &UiElement, other: &UiElement) -> bool {
    other.is_enabled
        && wheel.role == other.role
        && wheel.frame == other.frame
        && wheel.identifier == other.identifier
        && wheel.label == other.label
        && !other.traits.iter().any(|s| s == "webContent")
}

fn read(wheel: &UiElement) -> Result<&str, ToolFailure> {
    wheel
        .value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolFailure::Failed("The picker has no readable value.".into()))
}

fn changed() -> ToolFailure {
    ToolFailure::Failed(
        "Picker moved, changed or became covered. Read fresh refs before continuing.".into(),
    )
}

async fn sample(
    session: &dyn DeviceSession,
    wheel: &UiElement,
    point: Point,
) -> Result<String, ToolFailure> {
    let hit = unless_cancelled(session.hit_test(point))
        .await??
        .filter(|hit| same_wheel(wheel, hit))
        .ok_or_else(changed)?;
    Ok(read(&hit)?.to_owned())
}

impl Executor<'_> {
    pub(super) async fn set_picker_value(
        &self,
        session: &dyn DeviceSession,
        parsed: &ParsedCall,
        target: &TapTarget,
        wanted: &str,
        next: Option<bool>,
        max_steps: u8,
    ) -> Result<(ToolOutput, Option<UiElement>), ToolFailure> {
        let descriptor = session.device();
        let device = &descriptor.id;
        let tree = unless_cancelled(session.ui_tree()).await??;
        let wheel = self.element(device, &tree, target)?;
        let frame = wheel.frame;
        if role_key(&wheel.role) != "pickerwheel"
            || frame.height < 100.
            || frame.width <= 0.
            || frame.width >= frame.height
            || !wheel.is_enabled
            || wheel.traits.iter().any(|s| s == "webContent")
        {
            return Err(ToolFailure::Failed(
                "Expected an enabled native vertical picker wheel.".into(),
            ));
        }
        let wanted = wanted.trim();
        let mut value = read(wheel)?.to_owned();
        let center = wheel.center();
        targeting::check_point(session, &tree, wheel, center).await?;
        let mut seen = HashSet::new();
        while !matches(&value, wanted) {
            if seen.len() >= usize::from(max_steps) || !seen.insert(value.clone()) {
                return Err(ToolFailure::Failed(
                    "Picker search reached its step limit or repeated a row.".into(),
                ));
            }
            let down = next.or_else(|| direction(&value, wanted)).ok_or_else(|| {
                ToolFailure::Invalid("Give direction next or previous for a text picker.".into())
            })?;
            // One adjacent row on a standard iOS wheel. Verify that this point
            // still belongs to this wheel before each touch, even on retries.
            let at = Point::new(center.x, center.y + if down { 34. } else { -34. });
            targeting::check_point(session, &tree, wheel, at).await?;
            if sample(session, wheel, at).await? != value {
                return Err(changed());
            }
            if seen.len() == 1 {
                self.before_input(device).await?;
            } else if let Some(output) = self.before_more_input(device, parsed).await? {
                return Ok((output, None));
            }
            session.tap(at).await?;
            self.report.sent_so_far(if seen.len() == 1 {
                "Tapped the picker wheel.".into()
            } else {
                format!("Tapped the picker wheel {} times.", seen.len())
            });
            let deadline = tokio::time::Instant::now() + Duration::from_millis(1200);
            let mut previous = None;
            loop {
                // AX can announce the next value while UIKit is still animating
                // and ignoring touches. Space the two confirmations accordingly.
                pause(Duration::from_millis(if previous.is_none() {
                    180
                } else {
                    120
                }))
                .await?;
                let row = sample(session, wheel, center).await?;
                if row != value && previous.as_ref() == Some(&row) {
                    value = row;
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(ToolFailure::Failed(format!(
                        "Picker did not settle on a new row (last read {row:?}). Read fresh refs before retrying."
                    )));
                }
                previous = Some(row);
            }
        }
        let fresh = unless_cancelled(session.ui_tree()).await??;
        let mut found = fresh
            .flattened()
            .into_iter()
            .filter(|item| same_wheel(wheel, item));
        let selected = found.next().ok_or_else(changed)?;
        if found.next().is_some()
            || !matches(read(selected)?, wanted)
            || !matches(&sample(session, wheel, center).await?, wanted)
        {
            return Err(changed());
        }
        Ok((
            ToolOutput::text(format!(
                "Verified picker {} after {} changes.",
                target.describe(),
                seen.len()
            )),
            Some(fresh),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_only_whole_row_values() {
        assert!(matches("9 o’clock", "09"));
        assert!(matches("00 minutes", "0"));
        assert!(!matches("19 o’clock", "9"));
        assert!(!matches("9 o’clock", "9 minutes"));
        assert!(!matches("9.5", "9"));
        assert_eq!(direction("7 o’clock", "9"), Some(true));
        assert_eq!(direction("59 minutes", "04"), Some(false));
        assert_eq!(direction("pm", "AM"), Some(false));
        assert_eq!(direction("A", "B"), None);
    }
}
