use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use tether_core::flow::selector::{Element, Selector, Snapshot};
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
    let tree: Snapshot = serde_json::from_str(text).ok()?;
    (tree.screen.width > 0.0 && tree.screen.height > 0.0).then_some(tree)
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
        wheel |= role_key(&item.role) == "pickerwheel";
        let size = frame.width * frame.height;
        if size < area {
            area = size;
            hit = Some(item);
        } else if size == area {
            hit = None;
        }
    }
    hit.filter(|item| !wheel || role_key(&item.role) == "pickerwheel")
}

fn fraction(tree: &Snapshot, point: [f64; 2]) -> Option<Value> {
    let [width, height] = viewport(tree);
    let normalized = [point[0] / width, point[1] / height];
    normalized
        .iter()
        .all(|part| (0.0..=1.0).contains(part))
        .then(|| json!(normalized))
}

pub(super) fn gesture(
    request: &Request,
    tree: &Snapshot,
    private: &Private,
) -> Option<CapturedStep> {
    let args = &request.arguments;
    if request.tool == "swipe" {
        let from = fraction(
            tree,
            [args.get("from_x")?.as_f64()?, args.get("from_y")?.as_f64()?],
        )?;
        let to = fraction(
            tree,
            [args.get("to_x")?.as_f64()?, args.get("to_y")?.as_f64()?],
        )?;
        let duration = args
            .get("duration_ms")
            .and_then(Value::as_u64)
            .unwrap_or(300);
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
        tree.elements
            .iter()
            .find(|item| item.reference == reference)
    };
    let withheld = named
        .as_ref()
        .is_some_and(|value| super::contains_private(value, private))
        || item.is_some_and(|element| hidden(element, private));
    let selector = if withheld {
        None
    } else {
        named.or_else(|| anchor(tree, item?))
    };
    let target = selector.or_else(|| {
        let position = point.or_else(|| Some([item?.center.horizontal, item?.center.vertical]))?;
        fraction(tree, position)
    })?;
    let fragile = target.is_array();
    let (name, mut value) = match args.get("holdMs") {
        Some(duration) => (
            "long_press",
            json!({"long_press":{"target":target,"duration_ms":duration}}),
        ),
        None => ("tap", json!({"tap":target})),
    };
    if fragile {
        value["viewport"] = json!(viewport(tree));
    }
    let mut step = CapturedStep::new(name, value);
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
    let item = unique(tree, selector.clone())?;
    if hidden(item, private) {
        return None;
    }
    let replacement = anchor(tree, item)?;
    if replacement == *selector {
        return None;
    }
    *selector = replacement;
    Some(changed)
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
    for item in &after.elements {
        if hidden(item, private) || item.secure == Some(true) || item.focused {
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
