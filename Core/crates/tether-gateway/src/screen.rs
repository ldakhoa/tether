//! Devices and screens in the shape the tool reads.

use serde_json::{Map, Value, json};

/// A device of the fleet, or nothing for a kind the tool cannot name.
pub fn device(row: &Value) -> Option<Value> {
    let id = row["sessionId"].as_str()?;
    let kind = match row["kind"].as_str()? {
        kind @ ("simulator" | "emulator") => kind,
        _ => return None,
    };
    let system = row["platform"].as_str()?;
    let (platform, apple, target) = match system.to_ascii_lowercase().as_str() {
        "ios" => ("ios", Some("ios"), "mobile"),
        "ipados" => ("ios", Some("ipados"), "mobile"),
        "tvos" => ("ios", Some("tvos"), "tv"),
        "android" => ("android", None, "mobile"),
        _ => return None,
    };
    let mut device = json!({
        "platform": platform,
        "target": target,
        "kind": kind,
        "id": id,
        "name": row["displayName"].as_str().or(row["name"].as_str()).unwrap_or(id),
        "booted": row["state"] == "booted",
    });
    for (field, value) in [
        ("appleOs", apple),
        ("model", row["model"].as_str()),
        ("osVersion", row["osVersion"].as_str()),
    ] {
        if let Some(value) = value {
            device[field] = json!(value);
        }
    }
    Some(device)
}

/// Whether a person or an agent can read this device now.
pub fn readable(row: &Value) -> bool {
    row["state"] == "booted" && row["busy"] == false
}

/// The elements of the hub's `tree`. An element that is not on the screen is left out, as the
/// tool itself does. With `interactive` only the elements someone can act on stay. An element
/// keeps the ref the Mac gave it, so that an action finds the same one.
pub fn nodes(tree: &Value, interactive: bool) -> Vec<Value> {
    let none = Vec::new();
    tree["elements"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .filter(|element| element["offscreen"] != true)
        .enumerate()
        .filter(|(_, element)| !interactive || acts(element["role"].as_str().unwrap_or_default()))
        .map(|(index, element)| node(index, element))
        .collect()
}

fn node(index: usize, element: &Value) -> Value {
    let role = element["role"].as_str().unwrap_or("Other");
    let secure = element["secure"] == true;
    let reference = match element["ref"].as_str() {
        Some(reference) => reference.trim_start_matches('@').to_owned(),
        None => format!("e{}", index + 1),
    };
    let mut node = Map::from_iter([
        ("index".into(), json!(index)),
        ("ref".into(), json!(reference)),
        ("depth".into(), json!(0)),
        ("type".into(), json!(role)),
        ("kind".into(), json!(role.to_ascii_lowercase())),
        ("enabled".into(), json!(element["enabled"] != false)),
        (
            "hittable".into(),
            json!(acts(role) && element["enabled"] != false),
        ),
    ]);
    for field in ["label", "identifier", "selected", "focused", "checked"] {
        if !element[field].is_null() {
            node.insert(field.into(), element[field].clone());
        }
    }
    if secure {
        node.insert("password".into(), json!(true));
    } else if !element["value"].is_null() {
        node.insert("value".into(), element["value"].clone());
    }
    // The part that can be seen: a point in the rest of the frame is on another element.
    let frame = match &element["visibleFrame"] {
        Value::Null => &element["frame"],
        visible => visible,
    };
    if frame.is_object() {
        node.insert("rect".into(), frame.clone());
    }
    Value::Object(node)
}

/// The most changed lines one answer names.
const MAX_LINES: usize = 80;

/// What changed between two lists of [`nodes`].
pub fn change(before: &[Value], after: &[Value]) -> Value {
    let old: Vec<String> = before.iter().map(line).collect();
    let new: Vec<String> = after.iter().map(line).collect();
    let (gone, kept): (Vec<&String>, Vec<&String>) =
        old.iter().partition(|line| !new.contains(line));
    let removed = gone
        .iter()
        .map(|text| json!({"kind": "removed", "text": text}));
    let added = after
        .iter()
        .zip(&new)
        .filter(|(_, line)| !old.contains(line))
        .map(|(node, text)| json!({"kind": "added", "text": text, "ref": node["ref"]}));
    let mut lines: Vec<Value> = removed.chain(added).collect();
    let changed = lines.len();
    lines.truncate(MAX_LINES);
    json!({
        "summary": {
            "additions": changed - gone.len(),
            "removals": gone.len(),
            "unchanged": kept.len(),
        },
        "lines": lines,
        "truncated": changed > MAX_LINES,
    })
}

/// An element in one line, as the tool prints it.
fn line(node: &Value) -> String {
    let text = |field: &str| node[field].as_str().unwrap_or_default();
    let mut line = format!("@{} [{}] {:?}", text("ref"), text("kind"), text("label"));
    if let Some(value) = node["value"].as_str() {
        line += &format!(" [value:{value:?}]");
    }
    for (field, word, plain) in [
        ("enabled", "disabled", true),
        ("selected", "selected", false),
        ("checked", "checked", false),
    ] {
        if node[field].as_bool().unwrap_or(plain) != plain {
            line += &format!(" [{word}]");
        }
    }
    line
}

/// Whether an element of this role takes a touch or text.
fn acts(role: &str) -> bool {
    const ROLES: &[&str] = &[
        "button",
        "cell",
        "checkbox",
        "combobox",
        "disclosuretriangle",
        "edittext",
        "imagebutton",
        "key",
        "link",
        "menuitem",
        "picker",
        "pickerwheel",
        "popupbutton",
        "radiobutton",
        "searchfield",
        "securetextfield",
        "segmentedcontrol",
        "slider",
        "spinner",
        "stepper",
        "switch",
        "tab",
        "textarea",
        "textfield",
        "textview",
        "togglebutton",
    ];
    ROLES.contains(&role.to_ascii_lowercase().as_str())
}

/// Whether text can be typed into an element of this role. One that is not known to act on a
/// touch may hold a field, so only the others are ruled out.
pub fn takes_text(role: &str) -> bool {
    let role = role.to_ascii_lowercase();
    !acts(&role)
        || ["text", "search", "combobox", "cell"]
            .iter()
            .any(|word| role.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_keeps_what_can_be_seen_and_never_the_text_of_a_password() {
        let tree = json!({"elements": [
            {"ref": "@e7", "role": "StaticText", "label": "Welcome", "enabled": true,
             "frame": {"x": 0, "y": 0, "width": 10, "height": 10}},
            {"ref": "@e8", "role": "Button", "label": "Below", "enabled": true, "offscreen": true},
            {"ref": "@e9", "role": "SecureTextField", "label": "Password", "enabled": true,
             "secure": true, "value": "hunter2"},
            {"ref": "@e10", "role": "Button", "label": "Sign In", "enabled": false,
             "frame": {"x": 0, "y": 0, "width": 10, "height": 90},
             "visibleFrame": {"x": 0, "y": 0, "width": 10, "height": 40}},
        ]});
        let all = nodes(&tree, false);
        assert_eq!(
            all.iter().map(|node| &node["label"]).collect::<Vec<_>>(),
            ["Welcome", "Password", "Sign In"]
        );
        assert!(!json!(all).to_string().contains("hunter2"));
        assert_eq!(all[2]["rect"]["height"], 40);
        assert_eq!(all[2]["hittable"], false);
        let interactive = nodes(&tree, true);
        assert_eq!(interactive.len(), 2);
        assert_eq!(interactive[1]["ref"], "e10");
    }

    #[test]
    fn a_change_names_only_the_elements_that_differ() {
        let node = |reference: &str, label: &str| json!({"ref": reference, "kind": "button", "label": label});
        let before = [node("e1", "Reserve"), node("e2", "Back")];
        let after = [node("e1", "Reserved"), node("e2", "Back")];
        let change = change(&before, &after);
        assert_eq!(
            change["summary"],
            json!({"additions": 1, "removals": 1, "unchanged": 1})
        );
        assert_eq!(
            change["lines"],
            json!([
                {"kind": "removed", "text": "@e1 [button] \"Reserve\""},
                {"kind": "added", "text": "@e1 [button] \"Reserved\"", "ref": "e1"},
            ])
        );
    }

    #[test]
    fn a_button_takes_no_text_and_a_field_does() {
        for role in ["TextField", "SearchField", "EditText", "Cell", "Other"] {
            assert!(takes_text(role), "{role}");
        }
        for role in ["Button", "Switch", "Link"] {
            assert!(!takes_text(role), "{role}");
        }
    }

    #[test]
    fn a_phone_and_an_unknown_system_are_left_out() {
        let row = |kind: &str, platform: &str| json!({"sessionId": "a", "name": "A", "kind": kind, "platform": platform});
        assert!(device(&row("simulator", "iOS")).is_some());
        assert!(device(&row("physical", "iOS")).is_none());
        assert!(device(&row("simulator", "watchOS")).is_none());
    }
}
