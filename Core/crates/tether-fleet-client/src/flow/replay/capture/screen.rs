use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use tether_core::flow::selector::{Element, Selector, Snapshot};
use tether_core::model::Rect;
use tether_core::tools::{args::Args, defaults, reach};
use tether_core::ui::{fold, role_key};
use tether_hub_link::agent::Request;

use super::{CapturedStep, Private, sensitive};

const MAX_CHOICES: usize = 128;

pub(crate) fn read() -> Request {
    Request {
        tool: "query_ui_tree".into(),
        arguments: Default::default(),
    }
}

pub(crate) fn parse(text: &str) -> Option<Snapshot> {
    #[derive(serde::Deserialize)]
    struct Read {
        #[serde(flatten)]
        tree: Snapshot,
        #[serde(default)]
        omitted: usize,
    }
    let Read { tree, omitted } = serde_json::from_str(text).ok()?;
    (omitted == 0 && tree.screen.width > 0.0 && tree.screen.height > 0.0).then_some(tree)
}

pub(super) fn viewport(tree: &Snapshot) -> [f64; 2] {
    [tree.screen.width, tree.screen.height]
}

pub(super) fn field(tree: Option<&Snapshot>) -> Option<bool> {
    let mut focused = tree?.elements.iter().filter(|item| item.focused);
    let item = focused.next()?;
    if focused.next().is_some() || !item.enabled {
        return None;
    }
    match role_key(&item.role).as_str() {
        "securetextfield" | "password" => Some(true),
        "textfield" => item.secure,
        _ => item.secure.filter(|secure| *secure),
    }
}

fn usable(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 256
        && !name.contains("${")
        && !name.chars().any(char::is_control)
}

fn hidden(item: &Element, private: &Private) -> bool {
    [
        item.identifier.as_ref(),
        item.label.as_ref(),
        item.value.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|name| sensitive(name, private))
}

fn names(item: &Element) -> (Option<&str>, Option<&str>) {
    let id = item.identifier.as_deref().filter(|name| usable(name));
    let label = item.label.as_deref().filter(|name| usable(name));
    (id, label)
}

fn unique(tree: &Snapshot, selector: Value) -> Option<&Element> {
    match Selector::parse(selector).ok()?.matches(tree).as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

fn anchor(tree: &Snapshot, item: &Element) -> Option<Value> {
    let (id, label) = names(item);
    [
        id.map(|name| json!({"id":name})),
        label.map(|name| json!({"label":name,"exact":true})),
    ]
    .into_iter()
    .flatten()
    .find(|candidate| {
        unique(tree, candidate.clone()).is_some_and(|found| std::ptr::eq(found, item))
    })
}

/// The control a tap at `point` lands on: the smallest one there. A picker wheel holds no other
/// control, so when one is there too and is not the smallest, the two overlap and nothing in the
/// tree says which is in front. The step then keeps the position and takes neither name.
fn at_point(tree: &Snapshot, point: [f64; 2]) -> Option<&Element> {
    let mut hit: Option<&Element> = None;
    let mut area = f64::INFINITY;
    let mut wheel = false;
    let mut actions = 0;
    for item in &tree.elements {
        let Some(frame) = item.visible_frame.or(item.frame) else {
            continue;
        };
        if !item.enabled
            || point[0] < frame.x
            || point[1] < frame.y
            || point[0] >= frame.x + frame.width
            || point[1] >= frame.y + frame.height
            || matches!(
                role_key(&item.role).as_str(),
                "window" | "application" | "group" | "scrollarea"
            )
        {
            continue;
        }
        let role = role_key(&item.role);
        wheel |= role == "pickerwheel";
        if matches!(
            role.as_str(),
            "button" | "link" | "switch" | "toggle" | "checkbox"
        ) {
            actions += 1;
        }
        let size = frame.width * frame.height;
        if size < area {
            area = size;
            hit = Some(item);
        } else if size == area {
            hit = None;
        }
    }
    hit.filter(|item| {
        if wheel {
            role_key(&item.role) == "pickerwheel"
        } else {
            actions <= 1
        }
    })
}

fn fraction(tree: &Snapshot, point: [f64; 2]) -> Option<Value> {
    let [width, height] = viewport(tree);
    let normalized = [point[0] / width, point[1] / height];
    normalized
        .iter()
        .all(|part| (0.0..=1.0).contains(part))
        .then(|| json!(normalized))
}

fn visible_place(tree: &Snapshot, item: &Element, place: [f64; 2]) -> Option<[f64; 2]> {
    let frame = item.frame?;
    let clip = item.visible_frame.unwrap_or(frame);
    let point = reach::visible_touch_point(
        Rect::new(frame.x, frame.y, frame.width, frame.height),
        Rect::new(clip.x, clip.y, clip.width, clip.height),
        place,
    )?;
    let screen = Rect::new(0.0, 0.0, tree.screen.width, tree.screen.height);
    (item.enabled && screen.contains(point)).then_some([point.x, point.y])
}

fn relative(tree: &Snapshot, item: &Element, point: [f64; 2]) -> Option<[f64; 2]> {
    let frame = item.frame?;
    let place = [
        (point[0] - frame.x) / frame.width,
        (point[1] - frame.y) / frame.height,
    ];
    if !place.iter().all(|part| (0.0..=1.0).contains(part)) {
        return None;
    }
    let rounded = place.map(|part| (part * 10000.0).round() / 10000.0);
    // Losing an offset could promote a switch to a state command. Moving
    // across a clip or onto a neighbour also needs the original point.
    let projected = visible_place(tree, item, rounded)?;
    if (rounded == [0.5, 0.5] && projected != point)
        || !std::ptr::eq(at_point(tree, projected)?, item)
    {
        return None;
    }
    Some(rounded)
}

pub(super) fn gesture(
    request: &Request,
    tree: &Snapshot,
    private: &Private,
) -> Option<CapturedStep> {
    let (tool, args) = request.operation()?;
    if tool == "swipe" {
        let from = fraction(
            tree,
            [args.get("from_x")?.as_f64()?, args.get("from_y")?.as_f64()?],
        )?;
        let to = fraction(
            tree,
            [args.get("to_x")?.as_f64()?, args.get("to_y")?.as_f64()?],
        )?;
        // Direct swipes accept whole values such as 875.0 or "875".
        // Record the milliseconds the host uses, including the omission default.
        let duration = if args.contains_key("duration_ms") {
            Args::new(tool, &args)
                .int("duration_ms", 1, 60_000)
                .ok()?? as u64
        } else {
            defaults::SWIPE_MS
        };
        return Some(CapturedStep::new(
            "swipe",
            json!({"swipe":{"from":from,"to":to,"duration_ms":duration},"viewport":viewport(tree)}),
        ));
    }
    let point = args
        .get("x")
        .and_then(Value::as_f64)
        .zip(args.get("y").and_then(Value::as_f64))
        .map(|(horizontal, vertical)| [horizontal, vertical]);
    let named = args
        .get("identifier")
        .map(|id| json!({"id":id}))
        .or_else(|| args.get("label").map(|label| json!({"label": label})));
    let item = if let Some(name) = &named {
        unique(tree, name.clone())
    } else if let Some(position) = point {
        at_point(tree, position)
    } else {
        let reference = args.get("ref")?.as_str()?;
        let mut matches = tree
            .elements
            .iter()
            .filter(|item| item.reference == reference);
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(first)
    };
    let withheld = named
        .as_ref()
        .is_some_and(|value| super::contains_private(value, private))
        || item.is_some_and(|element| hidden(element, private));
    let derived = point.and_then(|point| relative(tree, item?, point));
    let selector = if withheld || (point.is_some() && derived.is_none()) {
        None
    } else {
        named.or_else(|| anchor(tree, item?))
    };
    // An explicit place belongs to this one named element. Never turn a
    // rejected offset into a centre press or a point on a different widget.
    let at = if let Some(value) = args.get("at") {
        let place = serde_json::from_value::<[f64; 2]>(value.clone()).ok()?;
        if selector.is_none() || point.is_some() || visible_place(tree, item?, place).is_none() {
            return None;
        }
        Some(value.clone())
    } else if let (Some(place), Some(_)) = (derived, &selector) {
        (place != [0.5, 0.5]).then(|| json!(place))
    } else {
        None
    };
    let target = selector.or_else(|| {
        let position = point.or_else(|| Some([item?.center.horizontal, item?.center.vertical]))?;
        fraction(tree, position)
    })?;
    let fragile = target.is_array();
    let (name, mut value) = match tool {
        "long_press" => (
            "long_press",
            json!({"long_press":{"target":target,"duration_ms":args["duration_ms"]}}),
        ),
        "tap" => ("tap", json!({"tap":target})),
        _ => return None,
    };
    if fragile {
        value["viewport"] = json!(viewport(tree));
    } else if let Some(place) = at {
        value[name]["at"] = place;
    }
    let mut step = CapturedStep::new(name, value);
    step.review =
        fragile || item.is_none_or(|item| is_switch(item) || !item.enabled || item.frame.is_none());
    step.withheld = withheld;
    step.secure_tap = item
        .is_some_and(|item| item.secure == Some(true) || role_key(&item.role) == "securetextfield");
    Some(step)
}

pub(super) fn reanchor(step: &Value, tree: &Snapshot, private: &Private) -> Option<Value> {
    let mut changed = step.clone();
    let selector = if let Some(target) = changed.get_mut("tap") {
        target
    } else {
        changed.get_mut("long_press")?.get_mut("target")?
    };
    let at = selector.as_object_mut()?.remove("at");
    let item = unique(tree, selector.clone())?;
    if hidden(item, private) {
        return None;
    }
    let replacement = anchor(tree, item)?;
    if replacement == *selector {
        return None;
    }
    *selector = replacement;
    if let Some(place) = at {
        selector["at"] = place;
    }
    Some(changed)
}

fn is_switch(item: &Element) -> bool {
    matches!(
        role_key(&item.role).as_str(),
        "switch" | "toggle" | "checkbox"
    )
}

fn control<'a>(step: &CapturedStep, tree: &'a Snapshot) -> Option<&'a Element> {
    let target = step.value.get("tap")?;
    let id = target.get("id")?.as_str()?;
    if !tree.checked_tap
        || target.get("at").is_some()
        || step.block.is_some()
        || step.value.get("expect").is_some()
        || step.withheld
        || !usable(id)
    {
        return None;
    }
    let item = unique(tree, target.clone())?;
    let frame = item.frame?;
    let clip = item.visible_frame.unwrap_or(frame);
    let reference = item.reference.strip_prefix("@e")?;
    if !is_switch(item)
        || item.checked.is_none()
        || item.secure == Some(true)
        || reference.starts_with('0')
        || reference.parse::<u64>().is_err()
        || !tether_core::ax_refs::is_element_ref(&item.reference)
        // A reachable last point does not imply an entirely visible switch.
        || visible_place(tree, item, [0.0, 0.0]).is_none()
        || frame.x + frame.width > (clip.x + clip.width).min(tree.screen.width)
        || frame.y + frame.height > (clip.y + clip.height).min(tree.screen.height)
    {
        return None;
    }
    for other in &tree.elements {
        if std::ptr::eq(other, item) {
            continue;
        }
        let role = role_key(&other.role);
        if other.reference == item.reference
            || other.identifier == item.identifier
            || matches!(
                role.as_str(),
                "alert" | "dialog" | "sheet" | "keyboard" | "tabbar"
            )
        {
            return None;
        }
        if matches!(
            role.as_str(),
            "window" | "application" | "group" | "scrollarea" | "list"
        ) {
            continue;
        }
        let other = other.visible_frame.or(other.frame)?;
        if other.x < frame.x + frame.width
            && frame.x < other.x + other.width
            && other.y < frame.y + frame.height
            && frame.y < other.y + other.height
        {
            return None;
        }
    }
    Some(item)
}

pub(crate) fn watch_switch(step: &CapturedStep, before: &Snapshot, reply: &str) -> bool {
    step.review
        && control(step, before).is_some()
        && tether_core::tools::reach::receipt(reply).is_some()
}

// The agent tree is flat. Exclude named buttons and captions contained in
// system chrome as well as the keyboard and tab bar rows themselves.
pub(super) fn transient(tree: &Snapshot) -> impl Fn(&Element) -> bool {
    let frames: Vec<_> = tree
        .elements
        .iter()
        .filter(|item| matches!(role_key(&item.role).as_str(), "keyboard" | "tabbar"))
        .filter_map(|item| item.visible_frame.or(item.frame))
        .take(17)
        .collect();
    move |item| {
        matches!(
            role_key(&item.role).as_str(),
            "keyboard" | "key" | "keycap" | "tabbar" | "tabbaritem"
        ) || frames.len() > 16
            || frames.iter().any(|frame| {
                (frame.x..frame.x + frame.width).contains(&item.center.horizontal)
                    && (frame.y..frame.y + frame.height).contains(&item.center.vertical)
            })
    }
}

/// Both observations must independently describe the same unmoved control.
/// A ref only identifies a row within one read and may be renumbered.
pub(crate) fn confirm_switch(
    step: &mut CapturedStep,
    before: &Snapshot,
    after: &Snapshot,
    later: &Snapshot,
    elapsed: std::time::Duration,
) {
    if elapsed > std::time::Duration::from_secs(3) {
        return;
    }
    let Some(first) = control(step, before) else {
        return;
    };
    for tree in [after, later] {
        let Some(item) = control(step, tree) else {
            return;
        };
        if !before.same_layout(tree)
            || before
                .elements
                .iter()
                .zip(&tree.elements)
                .any(|(old, new)| {
                    old.identifier != new.identifier
                        || old.label != new.label
                        || old.enabled != new.enabled
                })
            || first.role != item.role
            || first.frame != item.frame
            || first.visible_frame != item.visible_frame
            || first.label != item.label
            || first.identifier != item.identifier
            || first.checked == item.checked
        {
            return;
        }
    }
    let action = if first.checked == Some(false) {
        "turn_on"
    } else {
        "turn_off"
    };
    step.action = action.into();
    step.value = json!({(action):step.value["tap"]});
    step.review = false;
}

pub(super) fn effects(
    step: &mut CapturedStep,
    before: Option<&Snapshot>,
    after: &Snapshot,
    private: &Private,
) {
    let mut ids = HashMap::new();
    let mut labels = HashMap::new();
    for item in &after.elements {
        if let Some(id) = &item.identifier {
            *ids.entry(id.as_str()).or_insert(0) += 1;
        }
        if let Some(label) = &item.label {
            *labels.entry(fold(label)).or_insert(0) += 1;
        }
    }
    let mut previous_ids = HashSet::new();
    let mut previous_labels = HashSet::new();
    for item in before.into_iter().flat_map(|tree| &tree.elements) {
        if let Some(id) = &item.identifier {
            previous_ids.insert(id.as_str());
        }
        if let Some(label) = &item.label {
            previous_labels.insert(fold(label));
        }
    }
    let mut old = Vec::new();
    let mut appeared = Vec::new();
    let transient = transient(after);
    for item in &after.elements {
        if hidden(item, private) || item.secure == Some(true) || item.focused || transient(item) {
            continue;
        }
        let (id, label) = names(item);
        let label = label.filter(|text| labels.get(&fold(text)) == Some(&1));
        let id = id.filter(|text| ids.get(text) == Some(&1));
        let choice =
            if let Some(label) = label.filter(|text| !previous_labels.contains(&fold(text))) {
                (json!({"label":label,"exact":true}), true)
            } else if let Some(id) = id {
                (json!({"id":id}), !previous_ids.contains(id))
            } else if let Some(label) = label {
                (json!({"label":label,"exact":true}), false)
            } else {
                continue;
            };
        let list = if before.is_some() && choice.1 {
            &mut appeared
        } else {
            &mut old
        };
        if list.len() <= MAX_CHOICES {
            list.push(choice.0);
        }
    }
    step.before = appeared.is_empty();
    step.candidates = if step.before { old } else { appeared };
    step.more = step.candidates.len() > MAX_CHOICES;
    step.candidates.truncate(MAX_CHOICES);
}
