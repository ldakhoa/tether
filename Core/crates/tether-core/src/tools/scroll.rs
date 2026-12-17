//! The geometry of a targeted scroll (`scroll` with `until`): where each drag starts and ends,
//! how far the content really moved between two reads, and when the screen is at rest.
//!
//! A targeted scroll drags instead of swiping, and the finger slows to a stop before it lifts, so
//! the content has no momentum: it stops where the finger stopped, and the next read can be
//! taken at once instead of after waiting for deceleration to end.

use std::collections::HashMap;
use std::time::Duration;

use super::ToolFailure;
use super::call::ScrollDirection;
use super::session::unless_cancelled;
use crate::ax_refs::SCROLL_ROLES;
use crate::device::{DeviceSession, MOVE_INTERVAL, pause, pause_until};
use crate::model::{Point, Rect, TouchPhase, UiElement};
use crate::ui::role_key;

/// The share of the screen the first paging drag moves the content by when no container says
/// where the content scrolls. Later drags use the part of the screen that moved.
pub(super) const FIRST_PAGE_FRACTION: f64 = 0.5;
/// The most a container is believed to move per point of finger travel. A container that seems
/// to move more is paged more gently instead of being believed further.
pub(super) const MAX_GAIN: f64 = 8.0;
/// The share of the viewport each paging drag moves the content by. The rest is overlap with the
/// page before, so an element can never pass from beyond one edge to beyond the other between two
/// reads, even when the container moves a little more than the finger.
pub(super) const PAGE_FRACTION: f64 = 0.75;
/// How far the finger stays from the viewport's edges.
const MIN_INSET: f64 = 8.0;
const MAX_INSET: f64 = 40.0;
/// How far from the screen's top and bottom, and from its sides, a drag stays.
const TOP_BOTTOM_EDGE: f64 = 60.0;
const SIDE_EDGE: f64 = 24.0;
/// Below this, a target is close enough to the middle that a drag toward it would be noise.
const MIN_JUMP: f64 = 8.0;
/// A target farther than this many viewports away is taken for a frame the reader made up.
const MAX_JUMP_VIEWPORTS: f64 = 50.0;
/// The smallest movement, in points, taken for the content moving.
const MOVED: f64 = 0.75;
/// The longest wait for the screen to come to rest after a drag.
pub(super) const REST_WAIT: Duration = Duration::from_millis(1500);
const REST_PAUSE: Duration = Duration::from_millis(40);

/// Roles whose element takes a drag for itself (it slides, turns, types or pans), so a drag
/// meant for the container must not start on one.
const DRAG_TAKERS: &[&str] = &[
    "slider",
    "seekbar",
    "pickerwheel",
    "picker",
    "datepicker",
    "switch",
    "toggle",
    "textview",
    "textfield",
    "securetextfield",
    "edittext",
    "map",
    "webview",
    "webarea",
    "canvas",
];

/// Where across the viewport a drag may run, in order of preference: the middle first.
pub(super) const LANES: &[f64] = &[0.5, 0.3, 0.7, 0.15, 0.85];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    pub(super) fn of(direction: ScrollDirection) -> Self {
        match direction {
            ScrollDirection::Up | ScrollDirection::Down => Self::Vertical,
            ScrollDirection::Left | ScrollDirection::Right => Self::Horizontal,
        }
    }

    /// Where `rect` starts along the axis, and how long it is.
    fn span(self, rect: Rect) -> (f64, f64) {
        match self {
            Self::Vertical => (rect.y, rect.height),
            Self::Horizontal => (rect.x, rect.width),
        }
    }

    /// The same, across the axis.
    fn cross(self, rect: Rect) -> (f64, f64) {
        match self {
            Self::Vertical => (rect.x, rect.width),
            Self::Horizontal => (rect.y, rect.height),
        }
    }

    fn point(self, along: f64, across: f64) -> Point {
        match self {
            Self::Vertical => Point::new(across, along),
            Self::Horizontal => Point::new(along, across),
        }
    }
}

/// Which end of the content a scroll toward `direction` reaches.
pub(super) fn end_name(direction: ScrollDirection) -> &'static str {
    match direction {
        ScrollDirection::Down => "bottom",
        ScrollDirection::Up => "top",
        ScrollDirection::Right => "right end",
        ScrollDirection::Left => "left end",
    }
}

/// The direction that reveals content beyond the viewport's far edge (`true`) or near edge.
fn toward(axis: Axis, far: bool) -> ScrollDirection {
    match (axis, far) {
        (Axis::Vertical, true) => ScrollDirection::Down,
        (Axis::Vertical, false) => ScrollDirection::Up,
        (Axis::Horizontal, true) => ScrollDirection::Right,
        (Axis::Horizontal, false) => ScrollDirection::Left,
    }
}

fn inset(extent: f64) -> f64 {
    (extent * 0.08).clamp(MIN_INSET, MAX_INSET)
}

/// The longest drag that stays inside the viewport.
pub(super) fn longest_drag(area: Rect, axis: Axis) -> f64 {
    let (_, extent) = axis.span(area);
    (extent - 2.0 * inset(extent)).max(0.0)
}

/// A drag that moves the content by `length` points to reveal what lies toward `direction`,
/// along the lane at `lane` (0 to 1) across `region`. The finger moves opposite to the way the
/// content is revealed, along a stroke centred in the region: a shorter drag keeps clear of
/// both edges, where a bar that does not scroll often sits. `pull` (a share of the region)
/// shortens the stroke further, moving its start inward.
pub(super) fn drag(
    region: Rect,
    direction: ScrollDirection,
    length: f64,
    lane: f64,
    pull: f64,
) -> (Point, Point) {
    let axis = Axis::of(direction);
    let (start, extent) = axis.span(region);
    let (cross_start, cross_extent) = axis.cross(region);
    let across = cross_start + cross_extent * lane;
    let pull = extent * pull * 2.0;
    let length = length.min(longest_drag(region, axis) - pull).max(0.0);
    let middle = start + extent / 2.0;
    let (from, to) = match direction {
        ScrollDirection::Down | ScrollDirection::Right => {
            (middle + length / 2.0, middle - length / 2.0)
        }
        ScrollDirection::Up | ScrollDirection::Left => {
            (middle - length / 2.0, middle + length / 2.0)
        }
    };
    (axis.point(from, across), axis.point(to, across))
}

/// The part of `area` a drag may use: clear of the screen's edges, where a touch starts a system
/// gesture (Notification Center from the top, the Home indicator at the bottom, Back from the
/// left).
pub(super) fn safe_region(screen: Rect, area: Rect) -> Rect {
    let edges = Rect::new(
        screen.x + SIDE_EDGE,
        screen.y + TOP_BOTTOM_EDGE,
        (screen.width - 2.0 * SIDE_EDGE).max(0.0),
        (screen.height - 2.0 * TOP_BOTTOM_EDGE).max(0.0),
    );
    let x = area.x.max(edges.x);
    let y = area.y.max(edges.y);
    let right = (area.x + area.width).min(edges.x + edges.width);
    let bottom = (area.y + area.height).min(edges.y + edges.height);
    if right - x < 2.0 || bottom - y < 2.0 {
        // A container that lies entirely in an edge band is still dragged inside itself.
        return area;
    }
    Rect::new(x, y, right - x, bottom - y)
}

/// How fast the finger travels before it slows down, in points per second.
const GLIDE_SPEED: f64 = 1200.0;
/// The last stretch of a drag, over which the finger slows to a stop, and how long that takes.
/// A scroll view flings with the speed the finger had over its last few samples, whether or not
/// it then held still: only a finger that slowed down first leaves the content where it is.
const GLIDE_TAIL: f64 = 80.0;
const GLIDE_TAIL_TIME: Duration = Duration::from_millis(300);
/// How long the finger rests at the end before it lifts.
const GLIDE_REST: Duration = Duration::from_millis(60);

/// When each sample of a drag from `from` to `to` is sent, measured from the first, and where
/// the finger is then: at an even speed, then slowing to a stop over the last stretch.
pub(super) fn glide_samples(from: Point, to: Point) -> Vec<(Duration, Point)> {
    let length = ((to.x - from.x).powi(2) + (to.y - from.y).powi(2)).sqrt();
    if length < f64::EPSILON {
        return Vec::new();
    }
    let at = |travelled: f64| {
        let fraction = (travelled / length).min(1.0);
        Point::new(
            from.x + (to.x - from.x) * fraction,
            from.y + (to.y - from.y) * fraction,
        )
    };
    let tail = (length * 0.4).min(GLIDE_TAIL);
    let cruise = length - tail;
    let cruise_time = Duration::from_secs_f64(cruise / GLIDE_SPEED);
    let interval = MOVE_INTERVAL;
    let mut samples = Vec::new();
    let mut time = interval;
    while time < cruise_time {
        samples.push((time, at(GLIDE_SPEED * time.as_secs_f64())));
        time += interval;
    }
    let mut elapsed = Duration::ZERO;
    while elapsed < GLIDE_TAIL_TIME {
        elapsed = (elapsed + interval).min(GLIDE_TAIL_TIME);
        let progress = elapsed.as_secs_f64() / GLIDE_TAIL_TIME.as_secs_f64();
        let eased = 1.0 - (1.0 - progress).powi(2);
        samples.push((cruise_time + elapsed, at(cruise + tail * eased)));
    }
    samples
}

/// Drags the content from `from` to `to` so that it stops where the finger stops: no momentum,
/// so the screen is at rest as soon as the finger lifts.
pub(super) async fn glide(
    session: &dyn DeviceSession,
    from: Point,
    to: Point,
) -> Result<(), ToolFailure> {
    session.send_touch(TouchPhase::Began, from).await?;
    let moved = async {
        let start = tokio::time::Instant::now();
        for (offset, point) in glide_samples(from, to) {
            pause_until(start + offset).await?;
            session.send_touch(TouchPhase::Moved, point).await?;
        }
        pause(GLIDE_REST).await
    };
    if let Err(error) = moved.await {
        let _ = session.send_touch(TouchPhase::Cancelled, to).await;
        return Err(error.into());
    }
    session.send_touch(TouchPhase::Ended, to).await?;
    Ok(())
}

/// For a target the tree places outside the viewport (or under something at its edge), the
/// direction and length of the drag that brings it to the middle, at most one viewport at a
/// time. `None` when its frame cannot be trusted for that: empty, beside the viewport across the
/// axis, already in the middle, or implausibly far.
pub(super) fn jump(area: Rect, axis: Axis, target: Rect) -> Option<(ScrollDirection, f64)> {
    if target.width <= 0.0 || target.height <= 0.0 {
        return None;
    }
    let (cross_start, cross_extent) = axis.cross(area);
    let (target_cross, target_cross_extent) = axis.cross(target);
    if target_cross + target_cross_extent <= cross_start
        || target_cross >= cross_start + cross_extent
    {
        return None;
    }
    let (start, extent) = axis.span(area);
    let (target_start, target_extent) = axis.span(target);
    let delta = (target_start + target_extent / 2.0) - (start + extent / 2.0);
    if delta.abs() < MIN_JUMP || delta.abs() > extent * MAX_JUMP_VIEWPORTS {
        return None;
    }
    Some((
        toward(axis, delta > 0.0),
        delta.abs().min(longest_drag(area, axis)),
    ))
}

/// Whether a drag may start at `point`: nothing there but the container and its content, or
/// at least nothing that would take the drag for itself.
pub(super) fn lane_is_clear(scope: &UiElement, point: Point) -> bool {
    !scope.flattened().into_iter().skip(1).any(|element| {
        element.frame.contains(point) && DRAG_TAKERS.contains(&role_key(&element.role).as_str())
    })
}

/// How far the content moved between two reads of the same container.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Movement {
    /// By this many points along the axis; negative when it moved toward the start (up or left).
    Moved(f64),
    /// Not at all: elements seen in both reads are where they were.
    Still,
    /// The reads share no element to measure by.
    Unknown,
}

type Key<'a> = (
    String,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    i64,
    i64,
);

/// Elements inside `scope` (not `scope` itself) that only one element of it matches, by role,
/// label, identifier, value and size.
fn anchors(scope: &UiElement) -> HashMap<Key<'_>, Rect> {
    let mut seen: HashMap<Key<'_>, Option<Rect>> = HashMap::new();
    for element in scope.flattened().into_iter().skip(1) {
        if element.frame.width <= 0.0 || element.frame.height <= 0.0 {
            continue;
        }
        let key = (
            role_key(&element.role),
            element.label.as_deref(),
            element.identifier.as_deref(),
            element.value.as_deref(),
            element.frame.width.round() as i64,
            element.frame.height.round() as i64,
        );
        seen.entry(key)
            .and_modify(|frame| *frame = None)
            .or_insert(Some(element.frame));
    }
    seen.into_iter()
        .filter_map(|(key, frame)| frame.map(|frame| (key, frame)))
        .collect()
}

/// The content's movement between `before` and `after`, measured by the elements both reads
/// contain once: the median of the ones that moved. Headers pinned in place do not move and do
/// not count. When nothing moved but most of what was in `area` is gone, the content was
/// replaced (it moved past a whole viewport, or the screen changed), and how far is unknown.
pub(super) fn movement(before: &UiElement, after: &UiElement, axis: Axis, area: Rect) -> Movement {
    let earlier = anchors(before);
    let later = anchors(after);
    let mut shared = 0;
    let mut moved: Vec<f64> = Vec::new();
    for (key, frame) in &later {
        if let Some(old) = earlier.get(key) {
            shared += 1;
            let shift = axis.span(*frame).0 - axis.span(*old).0;
            if shift.abs() >= MOVED {
                moved.push(shift);
            }
        }
    }
    if !moved.is_empty() {
        moved.sort_by(f64::total_cmp);
        return Movement::Moved(moved[moved.len() / 2]);
    }
    let inside: Vec<_> = earlier
        .iter()
        .filter(|(_, frame)| area.contains(frame.center()))
        .collect();
    let gone = inside
        .iter()
        .filter(|(key, _)| !later.contains_key(*key))
        .count();
    if gone >= 2 && gone * 2 > inside.len() {
        return Movement::Unknown;
    }
    if shared == 0 && before != after {
        return Movement::Unknown;
    }
    Movement::Still
}

/// The span along the axis, inside `area`, of the elements that moved between `before` and
/// `after`, clipped to the element in `after` that holds them all: where the content really
/// scrolls, which may be less than the area a drag was given (a list under a fixed title, or one
/// that fills only part of the screen), and less than the rows that moved, some of which lie
/// beyond the list's edge.
pub(super) fn moving_band(
    before: &UiElement,
    after: &UiElement,
    axis: Axis,
    area: Rect,
) -> Option<(f64, f64)> {
    let earlier = anchors(before);
    let mut moved = Vec::new();
    for (key, frame) in anchors(after) {
        if let Some(old) = earlier.get(&key)
            && (axis.span(frame).0 - axis.span(*old).0).abs() >= MOVED
        {
            moved.push((key, frame, *old));
        }
    }
    let (mut low, mut high) = axis.span(area);
    high += low;
    let keys: Vec<_> = moved.iter().map(|(key, ..)| key.clone()).collect();
    if let Some(holder) = holder(after, &keys) {
        let (start, extent) = axis.span(holder.frame);
        low = low.max(start);
        high = high.min(start + extent);
    }
    let mut band: Option<(f64, f64)> = None;
    for (_, frame, old) in moved {
        for rect in [frame, old] {
            let (start, extent) = axis.span(rect);
            let (start, end) = (start.max(low), (start + extent).min(high));
            if end > start {
                band = Some(match band {
                    Some((a, b)) => (a.min(start), b.max(end)),
                    None => (start, end),
                });
            }
        }
    }
    band
}

/// The deepest element of `tree` (other than the elements themselves) with an area that holds
/// every element keyed by `keys`.
fn holder<'a>(tree: &'a UiElement, keys: &[Key<'_>]) -> Option<&'a UiElement> {
    fn count(node: &UiElement, keys: &[Key<'_>]) -> usize {
        let own = keys.iter().filter(|key| matches(node, key)).count();
        own + node
            .children
            .iter()
            .map(|child| count(child, keys))
            .sum::<usize>()
    }
    fn matches(node: &UiElement, key: &Key<'_>) -> bool {
        role_key(&node.role) == key.0
            && node.label.as_deref() == key.1
            && node.identifier.as_deref() == key.2
            && node.value.as_deref() == key.3
            && node.frame.width.round() as i64 == key.4
            && node.frame.height.round() as i64 == key.5
    }
    if keys.is_empty() || count(tree, keys) < keys.len() {
        return None;
    }
    let mut node = tree;
    while let Some(next) = node.children.iter().find(|child| {
        !keys.iter().any(|key| matches(child, key)) && count(child, keys) == keys.len()
    }) {
        node = next;
    }
    (node.frame.width > 0.0 && node.frame.height > 0.0).then_some(node)
}

/// Whether `scope` holds anything [`movement`] could measure by.
pub(super) fn has_anchors(scope: &UiElement) -> bool {
    !anchors(scope).is_empty()
}

/// The largest scrolling container in `scope`, by area, if its role says it scrolls.
pub(super) fn largest_container(scope: &UiElement) -> Option<&UiElement> {
    scope
        .flattened()
        .into_iter()
        .skip(1)
        .filter(|element| {
            element.frame.width > 0.0
                && element.frame.height > 0.0
                && std::iter::once(&element.role)
                    .chain(&element.traits)
                    .any(|role| SCROLL_ROLES.contains(&role_key(role).as_str()))
        })
        .max_by(|a, b| {
            (a.frame.width * a.frame.height).total_cmp(&(b.frame.width * b.frame.height))
        })
}

/// Reads the tree until the screen is at rest: nothing was drawn while it was read (when the
/// device tells), or two reads in a row agree, `previous` counting as the read before the first.
/// Gives the last read after [`REST_WAIT`].
pub(super) async fn read_at_rest(
    session: &dyn DeviceSession,
    mut previous: Option<UiElement>,
) -> Result<UiElement, ToolFailure> {
    let deadline = tokio::time::Instant::now() + REST_WAIT;
    loop {
        let drawn_before = session.display_change_token();
        let tree = unless_cancelled(session.ui_tree()).await??;
        let drawn_after = session.display_change_token();
        if (drawn_before.is_some() && drawn_before == drawn_after)
            || previous.as_ref() == Some(&tree)
            || tokio::time::Instant::now() >= deadline
        {
            return Ok(tree);
        }
        previous = Some(tree);
        pause(REST_PAUSE).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, y: f64) -> UiElement {
        UiElement::new("Cell", Rect::new(0., y, 300., 44.)).label(label)
    }

    fn list(rows: &[(&str, f64)]) -> UiElement {
        UiElement::new("Table", Rect::new(0., 100., 300., 400.)).children(
            std::iter::once(
                UiElement::new("Header", Rect::new(0., 100., 300., 30.)).label("Pinned"),
            )
            .chain(rows.iter().map(|(label, y)| row(label, *y)))
            .collect(),
        )
    }

    #[test]
    fn movement_is_measured_by_the_rows_that_moved_and_ignores_pinned_ones() {
        let before = list(&[("A", 150.), ("B", 200.), ("C", 250.)]);
        let after = list(&[("B", 100.), ("C", 150.), ("D", 200.)]);
        let area = Rect::new(0., 100., 300., 400.);
        assert_eq!(
            movement(&before, &after, Axis::Vertical, area),
            Movement::Moved(-100.)
        );
        assert_eq!(
            movement(&before, &before, Axis::Vertical, area),
            Movement::Still
        );
        // Rows replaced by others while the pinned header stays: moved past the viewport.
        let past = list(&[("P", 150.), ("Q", 200.), ("R", 250.)]);
        assert_eq!(
            movement(&before, &past, Axis::Vertical, area),
            Movement::Unknown
        );
        // One value that changed in place is not movement.
        let mut ticked = before.clone();
        ticked.children[1].value = Some("1".into());
        assert_eq!(
            movement(&before, &ticked, Axis::Vertical, area),
            Movement::Still
        );
        // Duplicates cannot be told apart, so they are not used.
        let twins = list(&[("A", 150.), ("A", 200.)]);
        let shifted = list(&[("A", 120.), ("A", 170.)]);
        assert_eq!(
            movement(&twins, &shifted, Axis::Vertical, area),
            Movement::Still
        );
    }

    #[test]
    fn drags_are_centred_in_the_viewport_and_move_opposite_to_the_content_revealed() {
        let area = Rect::new(0., 100., 300., 400.);
        let (from, to) = drag(area, ScrollDirection::Down, 300., 0.5, 0.);
        assert_eq!(from, Point::new(150., 450.));
        assert_eq!(to, Point::new(150., 150.));
        // Capped at the longest drag that stays clear of the edges.
        let (from, to) = drag(area, ScrollDirection::Up, 1000., 0.5, 0.);
        assert_eq!(from, Point::new(150., 132.));
        assert_eq!(to, Point::new(150., 468.));
        let (from, to) = drag(area, ScrollDirection::Right, 100., 0.25, 0.);
        assert_eq!(from, Point::new(200., 200.));
        assert_eq!(to, Point::new(100., 200.));
        // Pulled in by a tenth of the region at each end, the drag starts farther in.
        let (from, to) = drag(area, ScrollDirection::Down, 1000., 0.5, 0.1);
        assert_eq!(from, Point::new(150., 428.));
        assert_eq!(to, Point::new(150., 172.));
    }

    #[test]
    fn a_glide_moves_fast_then_slows_to_a_stop_at_its_end() {
        let (from, to) = (Point::new(200., 700.), Point::new(200., 200.));
        let samples = glide_samples(from, to);
        assert_eq!(samples.last().unwrap().1, to);
        assert!(samples.windows(2).all(|pair| pair[1].1.y <= pair[0].1.y));
        let speed = |pair: &[(Duration, Point)]| {
            (pair[0].1.y - pair[1].1.y) / (pair[1].0 - pair[0].0).as_secs_f64()
        };
        assert!(speed(&samples[..2]) > 1000.0);
        assert!(speed(&samples[samples.len() - 2..]) < 50.0);
        // 420 points at 1200 per second, then 300 ms to slow down.
        assert_eq!(samples.last().unwrap().0, Duration::from_millis(650));
        assert!(glide_samples(from, from).is_empty());
    }

    #[test]
    fn the_drag_region_keeps_clear_of_the_screens_edges() {
        let screen = Rect::new(0., 0., 402., 874.);
        assert_eq!(safe_region(screen, screen), Rect::new(24., 60., 354., 754.));
        let list = Rect::new(20., 300., 300., 200.);
        assert_eq!(safe_region(screen, list), Rect::new(24., 300., 296., 200.));
        let strip = Rect::new(0., 0., 402., 50.);
        assert_eq!(safe_region(screen, strip), strip);
    }

    #[test]
    fn jumps_only_to_plausible_frames_and_at_most_a_viewport_at_a_time() {
        let area = Rect::new(0., 100., 300., 400.);
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(0., 700., 300., 44.)),
            Some((ScrollDirection::Down, 336.))
        );
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(0., 500., 300., 44.)),
            Some((ScrollDirection::Down, 222.))
        );
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(0., -200., 300., 44.)),
            Some((ScrollDirection::Up, 336.))
        );
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(0., 700., 0., 44.)),
            None
        );
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(400., 700., 50., 44.)),
            None
        );
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(0., 280., 300., 44.)),
            None
        );
        assert_eq!(
            jump(area, Axis::Vertical, Rect::new(0., 100_000., 300., 44.)),
            None
        );
    }

    #[test]
    fn a_lane_over_a_control_that_takes_drags_is_not_clear() {
        let scope = list(&[("A", 150.)]).children(vec![
            UiElement::new("Slider", Rect::new(100., 300., 100., 30.)).label("Volume"),
        ]);
        assert!(!lane_is_clear(&scope, Point::new(150., 310.)));
        assert!(lane_is_clear(&scope, Point::new(150., 160.)));
        assert!(lane_is_clear(&scope, Point::new(50., 310.)));
    }
}
