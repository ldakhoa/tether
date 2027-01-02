use std::time::Duration;

use crate::ui::role_key;
use serde::Deserialize;
use serde_json::Value;

use super::Problem;
use super::selector::{Control, Element, Selector, Snapshot};

pub enum Condition {
    Selector { selector: Selector, visible: bool },
    Checked(Checked),
    Changes(Changes),
    FieldValue(FieldValue),
}

/// A state check chooses a single control before looking at its state.
pub struct Checked {
    pub(super) selector: Selector,
    pub(super) expected: bool,
}

impl Checked {
    pub(super) fn read<'a>(
        &self,
        snapshot: &'a Snapshot,
        first: &mut Option<Control>,
    ) -> Result<Option<&'a Element>, Problem> {
        match self.selector.matches(snapshot).as_slice() {
            [] => Ok(None),
            [item] if item.checked.is_some() => {
                let target = self.selector.control(item);
                if first.as_ref().is_some_and(|old| *old != target) {
                    return Err(Problem::environment(
                        "The control changed during the state check.",
                    ));
                }
                *first = Some(target);
                Ok(Some(*item))
            }
            [_] => Err(Problem::environment(
                "The device did not report the checked state.",
            )),
            _ => Err(Problem::environment(
                "More than one element matched the state check. Narrow the selector or give an index.",
            )),
        }
    }

    pub(super) fn test(&self, item: Option<&Element>) -> Result<(), Problem> {
        match item {
            None => Err(Problem::product("expected an element to appear")),
            Some(item) if item.checked == Some(self.expected) => Ok(()),
            Some(_) => Err(Problem::product("The checked state did not match.")),
        }
    }
}

pub struct FieldValue {
    id: Option<String>,
    expected: String,
    partial: bool,
    within: Option<Duration>,
}

impl FieldValue {
    fn check(&self, snapshot: &Snapshot) -> Result<(), Problem> {
        let mut focused = snapshot.elements.iter().filter(|item| item.focused);
        let unreadable = || Problem::environment("Cannot verify one readable, focused text field.");
        let item = focused.next().ok_or_else(unreadable)?;
        if focused.next().is_some()
            || !item.enabled
            || role_key(&item.role) != "textfield"
            || item.secure != Some(false)
        {
            return Err(unreadable());
        }
        if let Some(id) = &self.id {
            if item.identifier.as_ref() != Some(id) {
                return Err(Problem::product("The expected field does not have focus."));
            }
            if snapshot
                .elements
                .iter()
                .filter(|other| other.identifier.as_ref() == Some(id))
                .count()
                != 1
            {
                return Err(unreadable());
            }
        }
        // Neither the expected nor observed value belongs in a failure,
        // suggested selector, shared timeline or report.
        let actual = item
            .value
            .as_deref()
            .filter(|text| Some(*text) != item.label.as_deref())
            .ok_or_else(unreadable)?;
        if actual == self.expected || (self.partial && actual.contains(&self.expected)) {
            Ok(())
        } else {
            Err(Problem::product("The focused field value did not match."))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    #[serde(default)]
    appear: Vec<Expected>,
    #[serde(default)]
    gone: Vec<Expected>,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Expected {
    id: Option<String>,
    text: Option<String>,
    #[serde(default, alias = "ignoreNumbers")]
    ignore_numbers: bool,
    role: Option<String>,
    checked: Option<bool>,
    selected: Option<bool>,
}

fn number_shape(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut in_number = false;
    text.chars().filter_map(move |character| {
        let numeric = character.is_numeric();
        let repeated = numeric && in_number;
        in_number = numeric;
        (!repeated).then_some(if numeric { '0' } else { character })
    })
}

fn effect_role(role: &str) -> String {
    let key = role_key(role);
    if key == "statictext" {
        "text".into()
    } else {
        key
    }
}

impl Expected {
    fn validate(&mut self) -> Result<(), String> {
        self.role = self.role.as_deref().map(effect_role);
        if self.id.is_some() == self.text.is_some()
            || self
                .id
                .iter()
                .chain(&self.text)
                .chain(&self.role)
                .any(|name| name.trim().is_empty())
        {
            return Err("each expected element needs either id or text and no blank names".into());
        }
        if self.ignore_numbers {
            let Some(text) = self
                .text
                .as_mut()
                .filter(|text| text.chars().any(char::is_numeric))
            else {
                return Err("ignore_numbers needs text containing a number".into());
            };
            *text = number_shape(text).collect();
        }
        Ok(())
    }

    fn matches_label(&self, label: Option<&str>) -> bool {
        match (self.text.as_deref(), label) {
            (None, _) => true,
            (Some(expected), Some(actual)) if self.ignore_numbers => {
                expected.chars().eq(number_shape(actual))
            }
            (Some(expected), actual) => Some(expected) == actual,
        }
    }

    fn excludes(&self, required: &Self) -> bool {
        self.id == required.id
            && (self.ignore_numbers || !required.ignore_numbers)
            && self.matches_label(required.text.as_deref())
            && (self.role.is_none() || self.role == required.role)
            && (self.checked.is_none() || self.checked == required.checked)
            && (self.selected.is_none() || self.selected == required.selected)
    }

    fn present(&self, elements: &[Element]) -> Option<bool> {
        let mut present = Some(false);
        for element in elements {
            if (self.id.is_some() && self.id != element.identifier)
                || !self.matches_label(element.label.as_deref())
                || self
                    .role
                    .as_ref()
                    .is_some_and(|role| *role != effect_role(&element.role))
            {
                continue;
            }
            let states = [
                (self.checked, element.checked),
                (self.selected, element.selected),
            ];
            if states.iter().any(|(wanted, actual)| {
                wanted
                    .zip(*actual)
                    .is_some_and(|(expected, found)| expected != found)
            }) {
                continue;
            }
            if states
                .iter()
                .all(|(wanted, actual)| wanted.is_none() || actual.is_some())
            {
                return Some(true);
            }
            present = None;
        }
        present
    }
}

impl Changes {
    fn parse(value: Value) -> Result<Self, String> {
        if !value.is_object()
            || ["appear", "gone"]
                .iter()
                .filter_map(|key| value[key].as_array())
                .flatten()
                .any(|item| {
                    item.as_object()
                        .is_none_or(|fields| fields.values().any(Value::is_null))
                })
        {
            return Err("expect needs lists of elements without null fields".into());
        }
        let mut changes: Self = serde_json::from_value(value)
            .map_err(|_| "expect needs appear and/or gone lists with id or text, optional role and boolean checked, selected or ignore_numbers")?;
        if !(1..=64).contains(&(changes.appear.len() + changes.gone.len())) {
            return Err("expect needs 1 to 64 elements in total".into());
        }
        for group in [&mut changes.appear, &mut changes.gone] {
            for index in 0..group.len() {
                group[index].validate()?;
                if group[..index].contains(&group[index]) {
                    return Err("duplicate element in expect".into());
                }
            }
        }
        if changes
            .gone
            .iter()
            .any(|excluded| changes.appear.iter().any(|item| excluded.excludes(item)))
        {
            return Err("expect cannot require and exclude the same element".into());
        }
        Ok(changes)
    }

    fn check(&self, snapshot: &Snapshot) -> Result<(), Problem> {
        let mut unknown = None;
        let mut unmet = Vec::new();
        let mut unmet_indices = Vec::new();
        for (name, group, visible) in [("appear", &self.appear, true), ("gone", &self.gone, false)]
        {
            let offset = if visible { 0 } else { self.appear.len() };
            for (index, item) in group.iter().enumerate() {
                match item.present(&snapshot.elements) {
                    Some(shown) if shown == visible => (),
                    Some(_) => {
                        unmet.push(format!("{name} #{}", index + 1));
                        unmet_indices.push(offset + index);
                    }
                    None => unknown = Some((name, index + 1)),
                }
            }
        }
        if !unmet.is_empty() {
            let mut problem = Problem::product(format!("unmet expectations: {}", unmet.join(", ")));
            problem.unmet_indices = unmet_indices;
            return Err(problem);
        }
        if let Some((name, number)) = unknown {
            return Err(Problem::environment(format!(
                "device did not report the state for {name} #{number}"
            )));
        }
        Ok(())
    }
}

impl Condition {
    /// The whole condition held. No touch went out, so every entry belongs
    /// in the diagnosis. Keep selectors and private positions out of JUnit.
    pub(super) fn already_true(&self, private: bool) -> Problem {
        let mut reason = String::from("the expected change was already true before the touch");
        if let Self::Changes(changes) = self
            && !private
        {
            let positions = [("appear", &changes.appear), ("gone", &changes.gone)]
                .into_iter()
                .flat_map(|(group, items)| {
                    (1..=items.len()).map(move |entry| format!("{group} #{entry}"))
                })
                .collect::<Vec<_>>();
            reason.push_str(&format!(" ({})", positions.join(", ")));
        }
        Problem::product(reason)
    }

    pub(super) fn failure_positions(&self, unmet: Option<&[usize]>) -> Vec<Value> {
        let Self::Changes(changes) = self else {
            return Vec::new();
        };
        let mut positions = Vec::new();
        let mut offset = 0;
        for (group, items) in [("appear", &changes.appear), ("gone", &changes.gone)] {
            for (index, item) in items.iter().enumerate() {
                if unmet.is_some_and(|indices| !indices.contains(&(offset + index))) {
                    continue;
                }
                positions.push(serde_json::json!({
                    "group":group, "entry":index + 1, "before":unmet.is_none(),
                    "numeric":!item.ignore_numbers && item.text.as_ref().is_some_and(|text| text.chars().any(char::is_numeric))
                }));
            }
            offset += items.len();
        }
        positions
    }

    pub fn field_value(value: Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            id: Option<String>,
            equals: Option<String>,
            contains: Option<String>,
            #[serde(alias = "timeout")]
            within: Option<f64>,
        }
        let invalid =
            "field_value requires either equals or nonempty contains, optional id and within";
        if value
            .as_object()
            .is_none_or(|fields| fields.values().any(Value::is_null))
        {
            return Err(invalid.into());
        }
        let fields: Fields = serde_json::from_value(value).map_err(|_| invalid)?;
        if fields.id.as_ref().is_some_and(|id| id.trim().is_empty()) {
            return Err(invalid.into());
        }
        let (expected, partial) = match (fields.equals, fields.contains) {
            (Some(text), None) => (text, false),
            (None, Some(text)) if !text.is_empty() => (text, true),
            _ => return Err(invalid.into()),
        };
        Ok(Self::FieldValue(FieldValue {
            id: fields.id,
            expected,
            partial,
            within: fields.within.map(super::format::duration).transpose()?,
        }))
    }

    pub fn selector(name: &str, mut value: Value) -> Result<Self, String> {
        if name == "visible"
            && let Some(checked) = value
                .as_object_mut()
                .and_then(|fields| fields.remove("checked"))
        {
            let expected = checked.as_bool().ok_or("checked must be true or false")?;
            return Ok(Self::Checked(Checked {
                selector: Selector::parse(value)?,
                expected,
            }));
        }
        Ok(Self::Selector {
            selector: Selector::parse(value)?,
            visible: name == "visible",
        })
    }

    pub fn expect(value: Value) -> Result<Self, String> {
        if let Some(map) = value.as_object().filter(|map| map.len() == 1)
            && let Some((name @ ("visible" | "absent"), selector)) = map
                .iter()
                .next()
                .map(|(key, value)| (super::alias::native_step(key), value))
        {
            return Self::selector(name, selector.clone());
        }
        Changes::parse(value).map(Self::Changes)
    }

    pub fn timeout(&self, fallback: Duration) -> Duration {
        match self {
            Self::Selector { selector, .. } => selector.timeout(fallback),
            Self::Checked(state) => state.selector.timeout(fallback),
            Self::Changes(_) => fallback,
            Self::FieldValue(field) => field.within.unwrap_or(fallback),
        }
    }

    pub fn check(&self, snapshot: &Snapshot) -> Result<(), Problem> {
        self.check_control(snapshot, &mut None)
    }

    pub(super) fn check_control(
        &self,
        snapshot: &Snapshot,
        first: &mut Option<Control>,
    ) -> Result<(), Problem> {
        match self {
            Self::Checked(state) => state.test(state.read(snapshot, first)?),
            Self::Changes(changes) => changes.check(snapshot),
            Self::FieldValue(field) => field.check(snapshot),
            Self::Selector { selector, visible } => {
                if selector.matches(snapshot).is_empty() != *visible {
                    return Ok(());
                }
                Err(Problem::product(if *visible {
                    "expected an element to appear"
                } else {
                    "expected an element to disappear"
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn field_checks_require_one_explicit_comparison() {
        for invalid in [
            json!({}),
            json!({"contains":""}),
            json!({"equals":"x","id":""}),
            json!({"equals":"x","within":0}),
            json!({"equals":"x","contains":"x"}),
            json!({"equals":"x","secret":"hidden"}),
            json!({"equals":null}),
            json!({"equals":12}),
        ] {
            assert!(Condition::field_value(invalid).is_err());
        }
    }

    #[test]
    fn failed_checks_report_only_group_positions_and_edit_options() {
        let checks = Condition::expect(json!({
            "appear":[{"id":"hidden1"},{"text":"Page ٥"}],
            "gone":[{"text":"Page 23","ignore_numbers":true,"role":"button"},{"text":"Private"}]
        }))
        .unwrap();
        assert_eq!(
            checks.failure_positions(Some(&[1, 2])),
            vec![
                json!({"group":"appear","entry":2,"before":false,"numeric":true}),
                json!({"group":"gone","entry":1,"before":false,"numeric":false})
            ]
        );
        assert_eq!(
            checks.already_true(false).message,
            "the expected change was already true before the touch (appear #1, appear #2, gone #1, gone #2)"
        );
        assert_eq!(
            checks.already_true(true).message,
            "the expected change was already true before the touch"
        );
        let before = checks.failure_positions(None);
        assert_eq!(before.len(), 4);
        assert!(before.iter().all(|item| item["before"] == true));
        assert_eq!(before[0]["numeric"], false);
        assert_eq!(before[3]["numeric"], false);
        assert!(checks.failure_positions(Some(&[])).is_empty());
        assert!(
            Condition::expect(json!({"visible":"Next"}))
                .unwrap()
                .failure_positions(None)
                .is_empty()
        );
    }

    #[test]
    fn numeric_runs_are_required_and_the_remaining_label_is_literal() {
        for ignore in [false, true] {
            let mut item: Expected = serde_json::from_value(json!({
                "text":"Café #12:03", "ignore_numbers":ignore
            }))
            .unwrap();
            item.validate().unwrap();
            assert!(item.matches_label(Some("Café #12:03")));
            assert_eq!(item.matches_label(Some("Café #0:٥٦٧")), ignore);
            assert!(!item.matches_label(None));
            for other in [
                "Cafe #12:03",
                "café #12:03",
                "Café #:03",
                "Café #12:03 ",
                "Café #12.03",
                "Café #1203",
                "Café ##:03",
                "Café #-12:03",
            ] {
                assert!(!item.matches_label(Some(other)), "{other}");
            }
        }
    }
}
