use std::time::Duration;

use crate::ui::{fold, role_key};
use serde::Deserialize;
use serde_json::{Value, json};
use tether_reach::Frame;

use super::format::duration;

#[derive(Deserialize)]
pub struct Snapshot {
    #[serde(default, rename = "pinchRef")]
    pub pinch_ref: bool,
    #[serde(default, rename = "checkedTap")]
    pub checked_tap: bool,
    #[serde(default, rename = "scrollSearch")]
    pub scroll_search: bool,
    pub screen: Screen,
    pub elements: Vec<Element>,
}

fn same_frame(previous: Option<Frame>, current: Option<Frame>) -> bool {
    match (previous, current) {
        (Some(before), Some(after)) => {
            (before.x - after.x).abs() < 0.5
                && (before.y - after.y).abs() < 0.5
                && (before.width - after.width).abs() < 0.5
                && (before.height - after.height).abs() < 0.5
        }
        (None, None) => true,
        _ => false,
    }
}

impl Snapshot {
    pub fn same_layout(&self, other: &Self) -> bool {
        self.screen.width == other.screen.width
            && self.screen.height == other.screen.height
            && self.elements.len() == other.elements.len()
            && self
                .elements
                .iter()
                .zip(&other.elements)
                .all(|(previous, current)| {
                    previous.role == current.role
                        && (previous.center.horizontal - current.center.horizontal).abs() < 0.5
                        && (previous.center.vertical - current.center.vertical).abs() < 0.5
                        && same_frame(previous.frame, current.frame)
                        && same_frame(previous.visible_frame, current.visible_frame)
                })
    }
}

#[derive(Deserialize)]
pub struct Screen {
    pub width: f64,
    pub height: f64,
}

#[derive(Deserialize, PartialEq)]
pub struct Element {
    #[serde(rename = "ref")]
    pub reference: String,
    pub enabled: bool,
    #[serde(default)]
    pub focused: bool,
    pub secure: Option<bool>,
    pub center: Center,
    pub frame: Option<Frame>,
    #[serde(rename = "visibleFrame")]
    pub visible_frame: Option<Frame>,
    pub role: String,
    pub identifier: Option<String>,
    pub label: Option<String>,
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
}

#[derive(Deserialize, PartialEq)]
pub struct Center {
    #[serde(rename = "x")]
    pub horizontal: f64,
    #[serde(rename = "y")]
    pub vertical: f64,
}

/// A stable name for a state check, without a temporary ref or the value
/// being checked. Remember the row as well for a positional selector.
#[derive(PartialEq)]
pub(super) struct Control {
    role: String,
    id: Option<String>,
    row: Option<(Option<String>, f64, f64)>,
}

impl Element {
    fn input(&self) -> bool {
        let role = role_key(&self.role);
        role.contains("field")
            || role.contains("input")
            || role.contains("edit")
            || matches!(
                role.as_str(),
                "textarea" | "textview" | "textbox" | "password" | "searchbox"
            )
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selector {
    #[serde(skip)]
    bare: Option<String>,
    id: Option<String>,
    #[serde(alias = "text")]
    label: Option<String>,
    role: Option<String>,
    index: Option<usize>,
    exact: Option<bool>,
    #[serde(alias = "timeout")]
    within: Option<f64>,
}

impl Selector {
    pub fn parse(value: Value) -> Result<Self, String> {
        let mut selector = match value {
            Value::String(text) => Self {
                bare: Some(text),
                ..Self::default()
            },
            Value::Object(_) => serde_json::from_value(value).map_err(|error| error.to_string())?,
            _ => return Err("expected a selector string or mapping".into()),
        };
        if selector.exact.is_some() && selector.label.is_none() {
            return Err("exact requires label".into());
        }
        if let Some(seconds) = selector.within {
            duration(seconds)?;
        }
        selector.role = selector.role.map(|role| role_key(&role));
        let fields = [
            &selector.bare,
            &selector.id,
            &selector.label,
            &selector.role,
        ];
        if fields.iter().all(|field| field.is_none())
            || fields
                .into_iter()
                .flatten()
                .any(|text| text.trim().is_empty())
        {
            return Err("a selector needs a nonempty id, label or role".into());
        }
        Ok(selector)
    }

    pub fn timeout(&self, fallback: Duration) -> Duration {
        self.within
            .map(|seconds| duration(seconds).unwrap())
            .unwrap_or(fallback)
    }

    fn rank(&self, element: &Element) -> Option<u8> {
        if self
            .role
            .as_ref()
            .is_some_and(|role| *role != role_key(&element.role))
        {
            return None;
        }
        let id_matches = |wanted: &str| element.identifier.as_deref() == Some(wanted);
        if self.id.as_deref().is_some_and(|wanted| !id_matches(wanted)) {
            return None;
        }
        if self.bare.as_deref().is_some_and(id_matches) {
            return Some(0);
        }
        let Some(wanted) = self.label.as_ref().or(self.bare.as_ref()) else {
            return Some(0);
        };
        let wanted = fold(wanted);
        if let Some(label) = &element.label {
            let label = fold(label);
            if label == wanted {
                return Some(1);
            }
            if !self.exact.unwrap_or(false) && label.contains(&wanted) {
                return Some(2);
            }
        }
        (self.bare.is_some()
            && element.input()
            && element
                .value
                .as_deref()
                .is_some_and(|value| fold(value) == wanted))
        .then_some(3)
    }

    pub(super) fn control(&self, item: &Element) -> Control {
        Control {
            role: role_key(&item.role),
            id: item.identifier.clone(),
            row: (self.index.is_some() || item.identifier.is_none()).then(|| {
                (
                    item.label.clone(),
                    item.center.horizontal,
                    item.center.vertical,
                )
            }),
        }
    }

    pub(super) fn matched_label(&self, element: &Element) -> bool {
        !element.input() && matches!(self.rank(element), Some(1 | 2))
    }

    pub fn matches<'a>(&self, snapshot: &'a Snapshot) -> Vec<&'a Element> {
        let mut best = u8::MAX;
        let mut matched = Vec::new();
        for element in &snapshot.elements {
            if let Some(rank) = self.rank(element) {
                if rank < best {
                    matched.clear();
                    best = rank;
                }
                if rank == best {
                    matched.push(element);
                }
            }
        }
        if let Some(index) = self.index {
            return matched.get(index).copied().into_iter().collect();
        }
        matched
    }

    /// Says which elements an ambiguous selector matched, so the flow can name one: role, label
    /// and identifier of at most ten. A secure or editable element, and any text that is not a
    /// plain short name, shows only its role, never what was typed into it.
    pub fn candidates(matched: &[&Element]) -> String {
        const SHOWN: usize = 10;
        let mut parts: Vec<String> = matched
            .iter()
            .take(SHOWN)
            .map(|element| {
                let mut part = role_key(&element.role);
                let label = element
                    .label
                    .as_deref()
                    .filter(|text| element.secure != Some(true) && !element.input() && safe(text));
                if let Some(label) = label {
                    part.push_str(&format!(" \"{label}\""));
                }
                if let Some(id) = element.identifier.as_deref().filter(|text| safe(text)) {
                    part.push_str(&format!(" (id {id})"));
                }
                part
            })
            .collect();
        if matched.len() > SHOWN {
            parts.push(format!("and {} more", matched.len() - SHOWN));
        }
        parts.join("; ")
    }

    /// Up to three selectors that match one element each, with that element's id, label and role.
    /// A name that cannot stand in a flow, or that belongs to a field, is left out of both.
    pub fn repairs(&self, snapshot: &Snapshot) -> Vec<(Value, Value)> {
        let matches = self.matches(snapshot);
        let names: Vec<_> = [&self.bare, &self.id, &self.label]
            .into_iter()
            .flatten()
            .map(|text| key(text))
            .collect();
        let mut ranked = Vec::new();
        for element in snapshot.elements.iter().filter(|element| element.enabled) {
            let role = role_key(&element.role);
            let label = element
                .label
                .as_deref()
                .filter(|text| element.secure != Some(true) && !element.input() && safe(text));
            let id = element.identifier.as_deref().filter(|text| safe(text));
            let same = if matches.is_empty() {
                self.role.as_ref().is_some_and(|wanted| *wanted == role) && names.is_empty()
            } else {
                matches.iter().any(|other| std::ptr::eq(*other, element))
            };
            let mut distance = usize::MAX;
            for candidate in [id, label].into_iter().flatten().map(key) {
                for wanted in &names {
                    if wanted.is_empty() || candidate.is_empty() {
                        continue;
                    }
                    let length = candidate.len().max(wanted.len());
                    let edits = edit_distance(&candidate, wanted);
                    if edits <= (length / 3).max(1)
                        || (wanted.len() >= 3
                            && candidate.windows(wanted.len()).any(|part| part == wanted))
                    {
                        distance = distance.min(edits);
                    }
                }
            }
            if (role.contains("image") && distance != 0) || (!same && distance == usize::MAX) {
                continue;
            }
            ranked.push(((!same, distance, id.is_none()), element, id, label));
        }
        ranked.sort_by_key(|entry| entry.0);
        let mut repairs = Vec::new();
        for (_, element, id, label) in ranked.into_iter().take(32) {
            let mut candidates = Vec::new();
            if let Some(id) = id {
                candidates.push(json!({"id": id}));
                if safe(&element.role) {
                    candidates.push(json!({"id": id, "role": element.role}));
                }
            }
            if let Some(label) = label {
                candidates.push(json!({"label": label, "exact": true}));
                if safe(&element.role) {
                    candidates.push(json!({"label": label, "exact": true, "role": element.role}));
                }
            }
            for mut candidate in candidates {
                if let Some(within) = self.within {
                    candidate["within"] = json!(within);
                }
                if let Ok(selector) = Self::parse(candidate.clone())
                    && let [only] = selector.matches(snapshot).as_slice()
                    && std::ptr::eq(*only, element)
                {
                    let role = Some(element.role.as_str()).filter(|text| safe(text));
                    let mut about = json!({});
                    for (name, text) in [("id", id), ("label", label), ("role", role)] {
                        if let Some(text) = text {
                            about[name] = json!(text);
                        }
                    }
                    repairs.push((candidate, about));
                    break;
                }
            }
            if repairs.len() == 3 {
                break;
            }
        }
        repairs
    }
}

/// Whether a flow and a report can hold `text` as it is: short, visible and without a variable.
pub fn safe(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 128
        && !text.chars().any(char::is_control)
        && !text.contains("${")
        && !text.contains(['\u{2028}', '\u{2029}', '\u{fffe}', '\u{ffff}'])
}

fn key(text: &str) -> Vec<char> {
    fold(text)
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .take(128)
        .collect()
}

pub(super) fn edit_distance(left: &[char], right: &[char]) -> usize {
    let mut row: Vec<_> = (0..=right.len()).collect();
    for (index, first) in left.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = index + 1;
        for (column, second) in right.iter().enumerate() {
            let replace = diagonal + usize::from(first != second);
            diagonal = row[column + 1];
            row[column + 1] = replace.min(1 + row[column].min(diagonal));
        }
    }
    row[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_tracks_clipping_even_when_the_button_does_not_move() {
        let button = || screen(&[("button", "save", "Save")]);
        let full = Frame {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 40.0,
        };
        let mut before = button();
        let mut after = button();
        before.elements[0].frame = Some(full);
        after.elements[0].frame = Some(full);
        let clipped = Frame {
            height: 20.0,
            ..full
        };
        after.elements[0].visible_frame = Some(clipped);
        assert!(!before.same_layout(&after));
        assert!(!after.same_layout(&before));
        before.elements[0].visible_frame = Some(clipped);
        for changed in [
            Frame { y: 0.5, ..clipped },
            Frame {
                x: 1.0,
                width: 19.0,
                ..clipped
            },
            Frame {
                height: 19.0,
                ..clipped
            },
        ] {
            after.elements[0].visible_frame = Some(changed);
            assert!(!before.same_layout(&after));
        }
        after.elements[0].visible_frame = Some(Frame { y: 0.49, ..clipped });
        after.elements[0].label = Some("Saved".into());
        assert!(before.same_layout(&after));
    }

    fn screen(rows: &[(&str, &str, &str)]) -> Snapshot {
        let elements = rows
            .iter()
            .enumerate()
            .map(|(index, (role, id, label))| Element {
                reference: format!("@e{index}"),
                frame: None,
                visible_frame: None,
                enabled: true,
                focused: false,
                secure: None,
                center: Center {
                    horizontal: 10.0,
                    vertical: 20.0,
                },
                role: (*role).into(),
                identifier: Some((*id).into()),
                label: Some((*label).into()),
                value: Some("Hint".into()),
                checked: None,
                selected: None,
            })
            .collect();
        Snapshot {
            pinch_ref: false,
            checked_tap: false,
            scroll_search: false,
            elements,
            screen: Screen {
                width: 400.0,
                height: 800.0,
            },
        }
    }

    #[test]
    fn exact_before_partial_and_index_after_role_filtering() {
        let page = screen(&[
            ("Heading", "Save", "Title"),
            ("Button", "first", "Saved"),
            ("AXButton", "second", "Sávé"),
            ("TextField", "third", "Field"),
        ]);
        let find = |value| {
            Selector::parse(value)
                .unwrap()
                .matches(&page)
                .into_iter()
                .map(|element| element.reference.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(find(json!("Save")), ["@e0"]);
        assert_eq!(find(json!({"label":"save"})), ["@e2"]);
        assert_eq!(
            find(json!({"label":"sav", "role":"button", "index":1})),
            ["@e2"]
        );
        assert!(find(json!({"label":"sav", "exact":true})).is_empty());
        assert_eq!(find(json!("Hint")), ["@e3"]);
        assert!(find(json!({"label":"Hint"})).is_empty());
    }

    #[test]
    fn an_ambiguous_selector_names_its_candidates_without_typed_or_secret_text() {
        let mut rows: Vec<(&str, &str, &str)> = vec![
            ("Button", "save-a", "Save"),
            ("TextField", "", "typed-secret-text"),
            ("Button", "", "Save ${VAR}"),
        ];
        for _ in 0..10 {
            rows.push(("Button", "more", "Save"));
        }
        let mut page = screen(&rows);
        page.elements[2].secure = Some(true);
        let matched: Vec<&Element> = page.elements.iter().collect();
        let text = Selector::candidates(&matched);
        assert!(
            text.starts_with("button \"Save\" (id save-a); textfield; button"),
            "{text}"
        );
        assert!(!text.contains("typed-secret-text") && !text.contains("${VAR}"));
        assert!(!text.contains("Hint"), "a value is never shown");
        assert_eq!(
            text.matches(';').count(),
            10,
            "ten candidates and the count of the rest"
        );
        assert!(text.ends_with("and 3 more"), "{text}");
    }

    #[test]
    fn repairs_preserve_waits_and_never_use_secure_or_expandable_labels() {
        let mut page = screen(&[
            ("Button", "", "Save"),
            ("Button", "", "Save ${VAR}"),
            ("Button", "submit", "Save changes"),
        ]);
        page.elements[0].secure = Some(true);
        let selector = Selector::parse(json!({"label":"Save","within":2.5})).unwrap();
        assert_eq!(
            selector.repairs(&page),
            [(
                json!({"id":"submit","within":2.5}),
                json!({"id":"submit","label":"Save changes","role":"Button"})
            )]
        );
    }

    #[test]
    fn repairs_are_repeatable_unique_and_exclude_private_text() {
        let page = screen(&[
            ("Button", "one", "Save"),
            ("Button", "two", "Save"),
            ("Button", "same", "Save"),
            ("Button", "same", "Save"),
            ("SecureTextField", "", "Saved private input"),
            ("Image", "picture", "Save copy"),
        ]);
        let selector = Selector::parse(json!("Save")).unwrap();
        let repairs = selector.repairs(&page);
        let about = |id| json!({"id":id,"label":"Save","role":"Button"});
        assert_eq!(
            repairs,
            [
                (json!({"id":"one"}), about("one")),
                (json!({"id":"two"}), about("two"))
            ]
        );
        assert_eq!(selector.repairs(&page), repairs);
        for (candidate, _) in repairs {
            assert_eq!(Selector::parse(candidate).unwrap().matches(&page).len(), 1);
        }
        let page = screen(&[
            ("Button", "commit", "Save"),
            ("TextField", "", "Svae"),
            ("Image", "picture", "Save"),
        ]);
        assert_eq!(
            Selector::parse(json!("Savee")).unwrap().repairs(&page),
            [(
                json!({"id":"commit"}),
                json!({"id":"commit","label":"Save","role":"Button"})
            )]
        );
        assert!(
            Selector::parse(json!("Hint"))
                .unwrap()
                .repairs(&page)
                .is_empty()
        );
    }
}
