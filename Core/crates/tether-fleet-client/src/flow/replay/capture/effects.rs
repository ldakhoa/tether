//! Infer only repeatable changes. Keep the same two settling windows, four
//! candidates per direction, and input exclusions as the browser verifier.
//! We only have the visible accessibility rows here. Never use values,
//! coordinates, process output or a private field as an expectation.
use super::{Exchange, Private, sensitive, snapshot};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tether_core::flow::Problem;
use tether_core::flow::selector::{Element, Snapshot};
use tether_core::ui::role_key;
use tokio_util::sync::CancellationToken;

const LIMIT: usize = 4;

/// How long to wait before each look after a touch, in milliseconds: the first, the second, and
/// the third taken when those two differ.
#[derive(Clone, Copy)]
pub(super) struct Windows(pub(super) [u64; 3]);

impl Default for Windows {
    fn default() -> Self {
        Self([450, 1500, 450])
    }
}

#[derive(Ord, PartialOrd, Eq, PartialEq)]
enum Key {
    Id(String),
    Label(String, String),
}

impl Key {
    fn item(&self) -> Value {
        match self {
            Self::Id(id) => json!({"id":id}),
            Self::Label(role, text) => json!({"text":text,"role":role}),
        }
    }
}

#[derive(Copy, Clone, PartialEq)]
struct State {
    checked: Option<bool>,
    selected: Option<bool>,
}

pub(super) struct Screen {
    size: [f64; 2],
    rows: BTreeMap<Key, Option<State>>,
    fields: bool,
}

fn identifier(text: &str) -> bool {
    text.len() <= 120
        && !text.contains("://")
        && text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_:/.-".contains(&c))
        && !text
            .as_bytes()
            .windows(4)
            .any(|part| part.iter().all(u8::is_ascii_digit))
        && !text
            .as_bytes()
            .windows(32)
            .any(|part| part.iter().all(u8::is_ascii_alphanumeric))
}

fn private_name(text: &str) -> bool {
    let folded = text.to_lowercase();
    [
        "password",
        "secret",
        "token",
        "keycap",
        "passcode",
        "authcode",
        "api_key",
        "apikey",
        "api-key",
        "verification",
        "security code",
        "bearer",
    ]
    .iter()
    .any(|word| folded.contains(word))
        || folded
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| matches!(part, "pin" | "otp"))
}

fn field(item: &Element) -> bool {
    let role = role_key(&item.role);
    item.secure == Some(true)
        || item.focused
        || role == "key"
        || [
            "secure",
            "password",
            "input",
            "field",
            "edit",
            "keyboard",
            "keycap",
            "textarea",
            "textbox",
            "textview",
            "searchbox",
        ]
        .iter()
        .any(|part| role.contains(part))
        || item.identifier.as_deref().is_some_and(private_name)
}

impl Screen {
    fn from(tree: &Snapshot, private: &Private) -> Self {
        let fields = tree.elements.iter().any(field);
        let transient = super::screen::transient(tree);
        let mut rows = BTreeMap::new();
        for item in &tree.elements {
            let excluded = field(item)
                || transient(item)
                || [
                    item.identifier.as_ref(),
                    item.label.as_ref(),
                    item.value.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|word| sensitive(word, private));
            let key = if let Some(id) = &item.identifier {
                if !identifier(id) || sensitive(id, private) || private_name(id) {
                    continue;
                }
                Key::Id(id.clone())
            } else {
                // Use a much smaller label vocabulary than interactive Match.
                // Never infer from a screen with an editable control.
                let Some(label) = &item.label else { continue };
                if fields
                    || label.len() > 80
                    || label.trim().is_empty()
                    || !label
                        .chars()
                        .all(|c| c.is_alphabetic() || " -’'".contains(c))
                    || !label.chars().any(char::is_alphabetic)
                    || label.split_whitespace().any(|w| w.chars().count() >= 24)
                    || private_name(label)
                    || item.role.is_empty()
                    || item.role.len() > 49
                    || !item
                        .role
                        .bytes()
                        .all(|c| c.is_ascii_alphabetic() || b"_ -".contains(&c))
                    || private_name(&item.role)
                    || sensitive(&item.role, private)
                {
                    continue;
                }
                Key::Label(item.role.clone(), label.clone())
            };
            let state = State {
                checked: item.checked,
                selected: item.selected,
            };
            rows.entry(key)
                .and_modify(|value| *value = None)
                // A hidden or private control still occupies its identifier.
                // Its value cannot prove an appearance or disappearance.
                .or_insert((!excluded).then_some(state));
        }
        Self {
            size: super::screen::viewport(tree),
            rows,
            fields,
        }
    }

    fn changes(&self, next: &Self, later: &Self) -> Result<Value, Problem> {
        if self.size != next.size || self.size != later.size {
            return Err(Problem::environment(
                "The viewport changed while checking a touch.",
            ));
        }
        let eligible =
            |key: &Key| matches!(key, Key::Id(_)) || !(self.fields || next.fields || later.fields);
        let mut appear = Vec::new();
        for (key, state) in &next.rows {
            let Some(state) = state else {
                continue;
            };
            if !eligible(key) || later.rows.get(key) != Some(&Some(*state)) {
                continue;
            }
            let mut item = key.item();
            match self.rows.get(key) {
                None => {}
                Some(None) => continue,
                Some(Some(previous)) => {
                    if let (Some(old), Some(new)) = (previous.checked, state.checked)
                        && old != new
                    {
                        item["checked"] = json!(new);
                    }
                    if let (Some(old), Some(new)) = (previous.selected, state.selected)
                        && old != new
                    {
                        item["selected"] = json!(new);
                    }
                    if item.get("checked").is_none() && item.get("selected").is_none() {
                        continue;
                    }
                }
            }
            appear.push(item);
            if appear.len() == LIMIT {
                break;
            }
        }
        let gone: Vec<_> = self
            .rows
            .iter()
            .filter(|(key, state)| {
                state.is_some()
                    && eligible(key)
                    && !next.rows.contains_key(*key)
                    && !later.rows.contains_key(*key)
            })
            .take(LIMIT)
            .map(|(key, _)| key.item())
            .collect();
        if appear.is_empty() && gone.is_empty() {
            return Ok(Value::Null);
        }
        Ok(json!({"appear":appear,"gone":gone}))
    }
}

fn read(
    call: &mut Exchange<'_>,
    cancel: &CancellationToken,
    private: &Private,
    ms: u64,
) -> Result<Screen, Problem> {
    let until = Instant::now() + Duration::from_millis(ms);
    while !cancel.is_cancelled() {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let tree = snapshot(call)
                .ok_or_else(|| Problem::environment("Cannot check the screen after a touch."))?;
            return Ok(Screen::from(&tree, private));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(25)));
    }
    Err(Problem::environment("Verification cancelled."))
}

pub(super) fn before(tree: &Snapshot, private: &Private) -> Screen {
    Screen::from(tree, private)
}

pub(super) fn observe(
    before: Screen,
    call: &mut Exchange<'_>,
    cancel: &CancellationToken,
    private: &Private,
    Windows([first, second, third]): Windows,
) -> Result<Value, Problem> {
    let after = read(call, cancel, private, first)?;
    let later = read(call, cancel, private, second)?;
    // A delayed result can miss the first window. Require it to settle
    // in another sample instead of inferring a transient notification.
    if after.rows != later.rows || after.fields != later.fields {
        let final_state = read(call, cancel, private, third)?;
        return before.changes(&later, &final_state);
    }
    before.changes(&after, &later)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(items: Value) -> Screen {
        let mut tree = json!({"screen":{"width":300,"height":700},"elements":items});
        for (index, row) in tree["elements"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            row["ref"] = json!(format!("@e{index}"));
            row["center"] = json!({"x":40,"y":70});
            row["enabled"] = json!(true);
            if row.get("role").is_none() {
                row["role"] = json!("Button");
            }
        }
        let tree = serde_json::from_value(tree).unwrap();
        before(&tree, &Private::from(["hidden-fixture".to_owned()]))
    }

    #[test]
    fn a_tab_or_keyboard_button_is_never_automatic_evidence() {
        for role in ["TabBar", "Keyboard"] {
            let empty = sample(json!([]));
            let controls = sample(
                json!([{"role":role,"frame":{"x":0,"y":60,"width":300,"height":120}},
                {"role":"Button","identifier":"quick-action","label":"Search"}]),
            );
            assert_eq!(
                empty
                    .changes(&controls, &controls)
                    .unwrap_or_else(|error| panic!("{}", error.message)),
                Value::Null
            );
        }
    }

    #[test]
    fn automatic_effects_need_unique_stable_state_and_never_expose_private_controls() {
        let first = sample(json!([{"identifier":"option","checked":false},{"identifier":"toast"}]));
        let after = sample(json!([{"identifier":"option","checked":true},{"identifier":"early"}]));
        let late = sample(json!([{"identifier":"option","checked":true},{"identifier":"late"}]));
        assert_eq!(
            first
                .changes(&after, &late)
                .unwrap_or_else(|error| panic!("{}", error.message)),
            json!({"appear":[{"id":"option","checked":true}],"gone":[{"id":"toast"}]})
        );
        let empty = sample(json!([]));
        let focused = sample(
            json!([{"identifier":"option","focused":true},{"identifier":"toast","value":"hidden-fixture"}]),
        );
        let changed = first
            .changes(&focused, &focused)
            .unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(changed, Value::Null);
        let sensitive = sample(json!([
            {"identifier":"hidden-fixture"},{"identifier":"two"},{"identifier":"two"},
            {"identifier":"token-row"},{"identifier":"pin"},{"identifier":"row-2026"},
            {"label":"Edited"},{"identifier":"secret","role":"SecureTextField","secure":true},
            {"label":"Sensitive","role":"TextField","focused":true,"value":"private"}
        ]));
        assert_eq!(
            empty
                .changes(&sensitive, &sensitive)
                .unwrap_or_else(|error| panic!("{}", error.message)),
            Value::Null
        );
        assert_eq!(
            sensitive
                .changes(&empty, &empty)
                .unwrap_or_else(|error| panic!("{}", error.message)),
            Value::Null
        );
        let label =
            sample(json!([{"label":"Done"},{"label":"Time 23"},{"label":"hello@example.test"}]));
        assert_eq!(
            empty
                .changes(&label, &label)
                .unwrap_or_else(|error| panic!("{}", error.message)),
            json!({"appear":[{"role":"Button","text":"Done"}],"gone":[]})
        );
    }
}
