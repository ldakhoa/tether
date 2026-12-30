use std::time::Duration;

pub use tether_reach::schema;
use tether_reach::{Answer, Frame, Outcome, Target, UNSUPPORTED};

use super::session::unless_cancelled;
use super::{ToolFailure, ToolOutput};
use crate::ax_refs::{RefError, clipped_elements, intersection};
use crate::device::{DeviceSession, current_cancellation};
use crate::model::{DeviceError, Point, Rect, UiElement};
use crate::ui::{ElementQuery, is_interactive, role_key};

pub const STATE_CHANGED: &str =
    "The switch state or touch target could not be confirmed. No touch was sent.";
pub const COVERED: &str = "occluded: the target is covered. No touch was sent.";
pub const UNSTABLE: &str = "unstable: could not confirm the target. No touch was sent. Read the screen again (describe_ui with refs=true) and target what it shows.";
pub const DISABLED: &str = "disabled: the target is disabled. No touch was sent.";
/// A place inside an element (`at`) that its visible part does not include.
pub const OUTSIDE: &str = "outside: the chosen place is outside the visible part of the element. No touch was sent. Scroll the element into view or choose another place.";

/// What the simulator bridge (`TSBAccessibility.m`) reports when nothing is in front.
const NO_FRONTMOST: &str =
    "The simulator did not report a frontmost application. Is it still starting up?";

pub fn refusal(message: &str) -> Option<&'static str> {
    [COVERED, UNSTABLE, DISABLED, OUTSIDE, STATE_CHANGED]
        .into_iter()
        .find(|reason| message == *reason)
}

pub fn target_refusal(message: &str, reference: Option<&str>) -> Option<&'static str> {
    if let Some(reference) = reference
        && reference
            .strip_prefix("@e")
            .and_then(|digits| digits.parse::<u64>().ok())
            .is_some_and(|id| id > 0)
        && [RefError::Stale, RefError::LookAlike]
            .iter()
            .any(|error| message == error.message(reference))
    {
        return Some(UNSTABLE);
    }
    refusal(message)
}

/// What someone using a device over the network is told when an operation fails.
///
/// The message a tool reports here can quote the screen, a path on this Mac or another device's
/// name, so it never leaves the Mac. Its beginning picks one of the fixed sentences below, and the
/// only text added to them is the target the caller asked for.
pub fn remote_reason(
    message: &str,
    arguments: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    let named = |key: &str| arguments.get(key).and_then(serde_json::Value::as_str);
    let query = match (named("label"), named("identifier")) {
        (Some(label), None) => Some(ElementQuery::Label(label.into())),
        (None, Some(identifier)) => Some(ElementQuery::Identifier(identifier.into())),
        _ => None,
    };
    if let Some(query) = query {
        let target = query.description();
        let is = |start: String| message.starts_with(&start);
        if is(format!("No element with {target} is on screen.")) {
            let keyboard = if message.contains(" The keyboard is up,") {
                " The keyboard may cover it: hide the keyboard or scroll."
            } else {
                ""
            };
            return Some(format!(
                "No element with {target} is on screen. Read the UI tree to see what is there.{keyboard}"
            ));
        }
        if is(format!("{target} matches ")) {
            return Some(format!(
                "More than one element has {target}. Use a more specific label, an identifier or a ref."
            ));
        }
        if is(format!("The element with {target} is off screen at ")) {
            return Some(format!(
                "The element with {target} is off screen. Scroll it into view first."
            ));
        }
        let under_keyboard = is(format!("The element with {target} ("))
            && message.contains(" is partly under the keyboard")
            || is("Only ".into())
                && message.contains(&format!(" matches {target}, and the keyboard is up."));
        if under_keyboard {
            return Some(format!(
                "The element with {target} may be under the keyboard. Hide the keyboard first."
            ));
        }
    }
    if let Some(reference) = named("ref") {
        for error in [
            RefError::NoSnapshot,
            RefError::Forgotten,
            RefError::Unknown,
            RefError::Offscreen,
        ] {
            if message == error.message(reference) {
                return Some(
                    match error {
                        RefError::Offscreen => {
                            "offscreen: the target is outside the visible area. No touch was sent. Scroll it into view first."
                        }
                        _ => {
                            "unknown_ref: this ref is not from the current hold. No touch was sent. Read the UI tree for new refs."
                        }
                    }
                    .into(),
                );
            }
        }
    }
    if let Some(input) = missing_input(message) {
        return Some(input.sentence.into());
    }
    let fixed = if message == OUTSIDE {
        OUTSIDE
    } else if message == NO_FRONTMOST {
        "The device has no app in front yet. It may still be starting: wait a moment, then read the UI tree again."
    } else if message.starts_with("Timed out waiting for ") {
        "The device did not answer in time. Read the UI tree before repeating any input."
    } else if message.ends_with(" is not booted.") {
        "The device is not running. Boot it first."
    } else if message.starts_with("This device does not support ") {
        "This device does not support that operation."
    } else {
        return None;
    };
    Some(fixed.into())
}

/// A way to send input that the device does not have now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingInput {
    /// `touch`, `multi-touch` or `keyboard`.
    pub path: &'static str,
    /// What a remote caller is told.
    pub sentence: &'static str,
}

const INPUTS: [(&str, MissingInput); 3] = [
    (
        "multi-touch input",
        MissingInput {
            path: "multi-touch",
            sentence: "Multi-touch input is not available on this device now. Nothing was sent.",
        },
    ),
    (
        "touch input",
        MissingInput {
            path: "touch",
            sentence: "Touch input is not available on this device now. Nothing was sent.",
        },
    ),
    (
        "keyboard input",
        MissingInput {
            path: "keyboard",
            sentence: "Keyboard input is not available on this device now. Nothing was sent.",
        },
    ),
];

/// The input a failed call could not send, when that is the whole of `message`. A session checks
/// that it has the input before it sends any, and a call that had sent something says so around
/// the session's words, so the same call may be made again.
pub fn missing_input(message: &str) -> Option<MissingInput> {
    let rest = message.strip_prefix("This device does not support ")?;
    INPUTS.iter().find_map(|(words, input)| {
        let hint = rest.strip_prefix(words)?;
        (hint == "." || hint.starts_with(" (") || hint.starts_with(" on this ")).then_some(*input)
    })
}

pub fn receipt(text: &str) -> Option<serde_json::Value> {
    let record: serde_json::Value = serde_json::from_str(text.lines().next()?).ok()?;
    (record["reach"] == "verified").then_some(record)
}

fn rect(frame: Frame) -> Rect {
    Rect::new(frame.x, frame.y, frame.width, frame.height)
}

fn nonempty(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
}

fn find<'tree>(
    elements: &[(&'tree UiElement, Rect)],
    target: &Target,
) -> Result<(&'tree UiElement, Rect), Outcome> {
    let identifier = nonempty(&target.identifier);
    let mut count = 0;
    let mut found = None;
    let role = role_key(&target.role);
    for &(element, clip) in elements {
        let named = match identifier {
            Some(value) => nonempty(&element.identifier) == Some(value),
            None => nonempty(&element.label) == nonempty(&target.label),
        };
        if !named {
            continue;
        }
        count += 1;
        if role_key(&element.role) != role
            || nonempty(&target.label).is_some_and(|label| nonempty(&element.label) != Some(label))
            || !super::exec::same_place(element.frame, rect(target.frame))
        {
            continue;
        }
        found = match found {
            None => Some(Ok((element, clip))),
            Some(_) => Some(Err(())),
        };
    }
    found
        .and_then(Result::ok)
        .ok_or(Outcome::Missing { candidates: count })
}

fn same_element(element: &UiElement, hit: &UiElement) -> bool {
    role_key(&element.role) == role_key(&hit.role)
        && nonempty(&element.identifier) == nonempty(&hit.identifier)
        && nonempty(&element.label) == nonempty(&hit.label)
        && (nonempty(&element.label).is_some() || nonempty(&element.identifier).is_some())
        && super::exec::same_place(element.frame, hit.frame)
}

fn hits_target(target: &UiElement, hit: &UiElement, at: Point) -> bool {
    if same_element(target, hit) {
        return true;
    }
    if is_interactive(hit) {
        return false;
    }
    target.children.iter().any(|child| {
        !is_interactive(child) && child.frame.contains(at) && hits_target(child, hit, at)
    })
}

fn samples(target: &UiElement, visible: Rect) -> Vec<Point> {
    let preferred = target.tap_point();
    let mut points = Vec::with_capacity(10);
    if visible.contains(preferred) {
        points.push(preferred);
    }
    for (horizontal, vertical) in [
        (0.5, 0.5),
        (0.2, 0.5),
        (0.8, 0.5),
        (0.5, 0.2),
        (0.5, 0.8),
        (0.2, 0.2),
        (0.8, 0.2),
        (0.2, 0.8),
        (0.8, 0.8),
    ] {
        let point = Point::new(
            visible.x + visible.width * horizontal,
            visible.y + visible.height * vertical,
        );
        if visible.contains(point) && !points.contains(&point) {
            points.push(point);
        }
    }
    points
}

async fn probe(
    session: &dyn DeviceSession,
    element: &UiElement,
    clip: Rect,
    centre_only: bool,
    expected: Option<bool>,
) -> Result<Option<Outcome>, ToolFailure> {
    let visible = intersection(clip, element.frame);
    if visible.width <= 0.0
        || visible.height <= 0.0
        || (centre_only && !visible.contains(element.center()))
    {
        return Ok(Some(Outcome::Offscreen));
    }
    let mut blocker = None;
    let mut incomplete = false;
    let points = if centre_only {
        vec![element.center()]
    } else {
        samples(element, visible)
    };
    for (index, point) in points.into_iter().enumerate() {
        if current_cancellation().is_some_and(|token| token.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        match unless_cancelled(session.accessibility_hit(point)).await? {
            Err(DeviceError::Unsupported(_)) if index == 0 => return Ok(None),
            Err(error) => return Err(error.into()),
            Ok(None) => incomplete = true,
            Ok(Some(hit)) if hits_target(element, &hit, point) => {
                // A passive caption can locate a normal tap, but cannot confirm the
                // live value of the switch. Try another point on the control.
                if expected.is_some() && !same_element(element, &hit) {
                    incomplete = true;
                    continue;
                }
                confirm_state(&hit, expected)?;
                if !element.is_enabled || !hit.is_enabled {
                    return Ok(Some(Outcome::unknown("The target is disabled.")));
                }
                return Ok(Some(Outcome::Reachable {
                    point: [point.x, point.y],
                    at_centre: point == element.center(),
                    frame: Frame {
                        x: visible.x,
                        y: visible.y,
                        width: visible.width,
                        height: visible.height,
                    },
                }));
            }
            Ok(Some(hit)) if hit.frame.contains(point) => {
                blocker.get_or_insert_with(|| hit.role.chars().take(80).collect());
            }
            Ok(Some(_)) => incomplete = true,
        }
    }
    if incomplete || blocker.is_none() {
        Ok(Some(Outcome::unknown("No conclusive hit test.")))
    } else {
        Ok(Some(Outcome::Occluded { by: blocker }))
    }
}

pub(crate) fn switch_role(role: &str) -> bool {
    matches!(role_key(role).as_str(), "switch" | "toggle" | "checkbox")
}

fn confirm_state(element: &UiElement, expected: Option<bool>) -> Result<(), ToolFailure> {
    if let Some(expected) = expected
        && (!switch_role(&element.role)
            || crate::ui::checked_state(element, &role_key(&element.role)) != Some(expected))
    {
        return Err(ToolFailure::Failed(STATE_CHANGED.into()));
    }
    Ok(())
}

async fn confirm_point(
    session: &dyn DeviceSession,
    element: &UiElement,
    within: Rect,
    point: [f64; 2],
    rest: Rest,
) -> Result<Point, ToolFailure> {
    crate::device::pause(Duration::from_millis(80)).await?;
    let tree = session.ui_tree().await?;
    let mut candidates = clipped_elements(&tree).filter(|(row, _)| same_element(element, row));
    let unstable = || ToolFailure::Failed(UNSTABLE.into());
    let (current, clip) = candidates.next().ok_or_else(unstable)?;
    if candidates.next().is_some()
        || super::navigation::keyboard_top(&tree)
            .is_some_and(|top| current.frame.y < top && current.center().y >= top)
    {
        return Err(unstable());
    }
    if !current.is_enabled {
        return Err(ToolFailure::Failed(DISABLED.into()));
    }
    confirm_state(current, rest.expected())?;
    // The same part of the element as the first look: it is where it was, and the caller may
    // have kept the touch clear of something over the rest of it.
    match probe(
        session,
        current,
        intersection(clip, within),
        false,
        rest.expected(),
    )
    .await?
    {
        Some(Outcome::Reachable { point: next, .. })
            if (next[0] - point[0]).abs() < 0.5 && (next[1] - point[1]).abs() < 0.5 =>
        {
            Ok(Point::new(next[0], next[1]))
        }
        Some(Outcome::Occluded { .. }) => Err(ToolFailure::Failed(COVERED.into())),
        _ => Err(unstable()),
    }
}

/// Where `at` puts a touch on an element. Fractions use its full frame and 1 is the last point inside
/// the frame (the frame itself does not contain its far edge). The place has to be in the part of
/// the element the screen shows.
pub fn visible_touch_point(frame: Rect, clip: Rect, at: [f64; 2]) -> Option<Point> {
    if !at.iter().all(|axis| (0.0..=1.0).contains(axis)) {
        return None;
    }
    let visible = intersection(clip, frame);
    let along = |start: f64, size: f64, fraction: f64| {
        let inset = (size / 2.0).min(0.5);
        (start + size * fraction).min(start + size - inset)
    };
    let point = Point::new(
        along(frame.x, frame.width, at[0]),
        along(frame.y, frame.height, at[1]),
    );
    (visible.width > 0.0 && visible.height > 0.0 && visible.contains(point)).then_some(point)
}

fn place(element: &UiElement, clip: Rect, at: [f64; 2]) -> Result<Point, ToolFailure> {
    visible_touch_point(element.frame, clip, at).ok_or_else(|| ToolFailure::Failed(OUTSIDE.into()))
}

/// Whether a touch at `point` reaches `element`: `None` on a device without hit tests.
async fn reaches(
    session: &dyn DeviceSession,
    element: &UiElement,
    point: Point,
) -> Result<Option<bool>, ToolFailure> {
    match unless_cancelled(session.accessibility_hit(point)).await? {
        Err(DeviceError::Unsupported(_)) => Ok(None),
        Err(error) => Err(error.into()),
        Ok(None) => Err(ToolFailure::Failed(UNSTABLE.into())),
        Ok(Some(hit)) if hits_target(element, &hit, point) => Ok(Some(true)),
        Ok(Some(hit)) if hit.frame.contains(point) => Ok(Some(false)),
        Ok(Some(_)) => Err(ToolFailure::Failed(UNSTABLE.into())),
    }
}

/// Like [`touch`], for the place `at` inside the element instead of the best reachable one. The
/// hit test looks at that place alone: a covered place is refused as a covered centre is.
pub(super) async fn touch_at(
    session: &dyn DeviceSession,
    element: &UiElement,
    clip: Rect,
    at: [f64; 2],
    rest: Rest,
) -> Result<(Point, bool), ToolFailure> {
    let timed_out =
        |_| ToolFailure::Failed("Touch verification timed out. No touch was sent.".into());
    if !element.is_enabled {
        return Err(ToolFailure::Failed(DISABLED.into()));
    }
    let point = place(element, clip, at)?;
    let first = unless_cancelled(tokio::time::timeout(
        Duration::from_secs(4),
        reaches(session, element, point),
    ))
    .await?
    .map_err(timed_out)??;
    match first {
        None => return Ok((point, false)),
        Some(false) => return Err(ToolFailure::Failed(COVERED.into())),
        Some(true) if rest == Rest::Proven => return Ok((point, true)),
        Some(true) => {}
    }
    // The element was not known to hold still: look again a moment later, as `touch` does.
    let again = async {
        crate::device::pause(Duration::from_millis(80)).await?;
        let tree = session.ui_tree().await?;
        let mut candidates = clipped_elements(&tree).filter(|(row, _)| same_element(element, row));
        let unstable = || ToolFailure::Failed(UNSTABLE.into());
        let (current, clip) = candidates.next().ok_or_else(unstable)?;
        if candidates.next().is_some() || !super::exec::same_place(current.frame, element.frame) {
            return Err(unstable());
        }
        if place(current, clip, at)? != point {
            return Err(unstable());
        }
        match reaches(session, current, point).await? {
            Some(true) => Ok(point),
            Some(false) => Err(ToolFailure::Failed(COVERED.into())),
            None => Err(unstable()),
        }
    };
    let checked = unless_cancelled(tokio::time::timeout(Duration::from_secs(6), again))
        .await?
        .map_err(timed_out)??;
    Ok((checked, true))
}

/// What is known about an element holding still when its touch point is looked for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Rest {
    /// It is somewhere else than it was, or still moving: no touch may follow.
    Moving,
    /// It is where an earlier read had it. A second look at the screen has to agree.
    Unmoved,
    /// Both live looks must also agree on this state. No fallback without hit testing.
    Checked(bool),
    /// Live checks a moment apart, just now, already found it in the same place.
    Proven,
}

impl Rest {
    fn expected(self) -> Option<bool> {
        match self {
            Self::Checked(expected) => Some(expected),
            _ => None,
        }
    }

    /// For an element whose rest the second look has to confirm.
    pub(super) fn confirmed(unmoved: bool) -> Self {
        if unmoved { Self::Unmoved } else { Self::Moving }
    }
}

/// The point to touch, and whether hit tests confirmed it. A device without hit tests gets
/// `fallback`.
pub(super) async fn touch(
    session: &dyn DeviceSession,
    element: &UiElement,
    clip: Rect,
    fallback: Point,
    rest: Rest,
) -> Result<(Point, bool), ToolFailure> {
    let timed_out =
        |_| ToolFailure::Failed("Touch verification timed out. No touch was sent.".into());
    confirm_state(element, rest.expected())?;
    let outcome = unless_cancelled(tokio::time::timeout(
        Duration::from_secs(4),
        probe(session, element, clip, false, rest.expected()),
    ))
    .await?
    .map_err(timed_out)??;
    match outcome {
        None if matches!(rest, Rest::Checked(_)) => Err(ToolFailure::Failed(STATE_CHANGED.into())),
        None => Ok((fallback, false)),
        Some(_) if !element.is_enabled => Err(ToolFailure::Failed(DISABLED.into())),
        Some(Outcome::Reachable { point, .. }) if rest == Rest::Proven => {
            Ok((Point::new(point[0], point[1]), true))
        }
        Some(Outcome::Reachable { point, .. })
            if matches!(rest, Rest::Unmoved | Rest::Checked(_)) =>
        {
            let checked = unless_cancelled(tokio::time::timeout(
                Duration::from_secs(6),
                confirm_point(session, element, clip, point, rest),
            ))
            .await?
            .map_err(timed_out)??;
            Ok((checked, true))
        }
        Some(Outcome::Occluded { .. }) => Err(ToolFailure::Failed(COVERED.into())),
        Some(Outcome::Offscreen) => Err(ToolFailure::Failed(
            "offscreen: scroll the target into view.".into(),
        )),
        _ => Err(ToolFailure::Failed(UNSTABLE.into())),
    }
}

pub(super) async fn inspect(
    session: &dyn DeviceSession,
    tree: &UiElement,
    targets: &[Target],
) -> Result<ToolOutput, ToolFailure> {
    let elements: Vec<_> = clipped_elements(tree).collect();
    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        let outcome = match find(&elements, target) {
            Err(reason) => reason,
            Ok((element, _)) if !element.is_enabled => Outcome::unknown("The target is disabled."),
            Ok((element, clip)) => probe(session, element, clip, target.centre_only, None)
                .await?
                .unwrap_or_else(|| Outcome::unknown(UNSUPPORTED)),
        };
        results.push(outcome);
    }
    Ok(ToolOutput::text(
        serde_json::json!(Answer { results }).to_string(),
    ))
}
