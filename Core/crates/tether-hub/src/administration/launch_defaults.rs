//! What a launch of an app gets without asking, for the fleet page. The names are shown, the
//! values never: they go in and stay in `launch-defaults.json`. Which of the hub's own variables
//! an app is given is the operator's choice alone, so `environment_from` cannot be written here.

use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Map, Value, json};
use tether_hub_link::launch_defaults::{MAX_APPS, MAX_VARIABLES};
use tether_hub_link::refusal::Code;

use super::editing::{changed, changing, lock, object, sent_version, version, without_folder};
use super::{Answer, By, coded, not_saved, ok, only_fields, refusal};
use crate::fleet::{Shared, environment_value};
use crate::journal::Detail;
use crate::launch_defaults::{self, FILE};

const UNKNOWN: &str = "There are no launch defaults for this app.";
/// How many names one event carries.
const MAX_KEYS: usize = 20;

pub(super) fn read(shared: &Shared, text: bool) -> Answer {
    ok(view(shared), text, write)
}

fn view(shared: &Shared) -> Value {
    let version = version(shared, FILE);
    let (apps, refused) = match launch_defaults::read(shared.state.path(), environment_value) {
        Ok(defaults) => (defaults.page(), None),
        // The hub goes on with the last good ones.
        Err(message) => (
            shared.launch_defaults().page(),
            Some(without_folder(shared, &message)),
        ),
    };
    let mut view = json!({
        "version": version, "apps": apps,
        "most_apps": MAX_APPS, "most_variables": MAX_VARIABLES,
    });
    if let Some(refused) = refused {
        view["refused"] = refused.into();
    }
    view
}

fn write(view: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let apps = view["apps"].as_array().map_or(&[][..], Vec::as_slice);
    if apps.is_empty() {
        writeln!(
            out,
            "No launch defaults: a launch gets what its caller gives."
        )?;
    }
    for app in apps {
        let mut parts = Vec::new();
        for (field, words) in [
            ("arguments", "arguments"),
            ("variables", "variables"),
            ("from_hub", "from the environment"),
        ] {
            let names: Vec<&str> = (app[field].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            if !names.is_empty() {
                parts.push(format!("{words} {}", names.join(", ")));
            }
        }
        if parts.is_empty() {
            parts.push("nothing".to_owned());
        }
        let id = app["app"].as_str().unwrap_or_default();
        writeln!(out, "{id}: {}", parts.join("; "))?;
    }
    match view["refused"].as_str() {
        Some(refused) => writeln!(out, "The hub refused the changed file: {refused}"),
        None => Ok(()),
    }
}

pub(super) async fn set(
    shared: &Arc<Shared>,
    by: &By,
    app: String,
    body: Value,
    text: bool,
) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["version", "arguments", "variables"])?;
        let sent = sent_version(&body)?;
        let arguments = object(&body, "arguments")?;
        let variables = object(&body, "variables")?;
        let names: Vec<String> = [arguments, variables]
            .into_iter()
            .flatten()
            .flat_map(Map::keys)
            .cloned()
            .collect();
        if names.is_empty() {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "Give at least one launch argument or variable.",
            ));
        }
        edit(shared, by, "launch-defaults-set", &app, names, &sent, |apps| {
            let entry = apps.entry(app.clone()).or_insert_with(|| json!({}));
            change(entry, "arguments", arguments);
            for (name, value) in variables.into_iter().flatten() {
                if value.is_null() {
                    withdraw(entry, name);
                } else if from_hub(entry, name) {
                    return Err(coded(
                        StatusCode::CONFLICT,
                        Code::LocalOnly,
                        &format!(
                            "The hub reads the value of {name} from its own environment, so it is changed there. Here you can only take the variable away."
                        ),
                    ));
                }
            }
            change(entry, "environment", variables);
            Ok(())
        })?;
        Ok(read(shared, text))
    })
    .await
}

pub(super) async fn remove(
    shared: &Arc<Shared>,
    by: &By,
    app: String,
    body: Value,
    text: bool,
) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["version"])?;
        let sent = sent_version(&body)?;
        edit(
            shared,
            by,
            "launch-defaults-remove",
            &app,
            Vec::new(),
            &sent,
            |apps| match apps.remove(&app) {
                Some(_) => Ok(()),
                None => Err(refusal(StatusCode::NOT_FOUND, UNKNOWN)),
            },
        )?;
        Ok(read(shared, text))
    })
    .await
}

/// Puts `wanted` into the part `field` of an app's entry: a value replaces, null takes away, and
/// a name that is not in it stays.
fn change(entry: &mut Value, field: &str, wanted: Option<&Map<String, Value>>) {
    let Some(wanted) = wanted else { return };
    let mut now = entry[field].as_object().cloned().unwrap_or_default();
    for (name, value) in wanted {
        if value.is_null() {
            now.remove(name);
        } else {
            now.insert(name.clone(), value.clone());
        }
    }
    entry[field] = now.into();
}

/// Whether an app's entry says anything of `name`.
fn has(entry: &Value, name: &str) -> bool {
    let given = |field: &str| entry[field].get(name).is_some();
    given("arguments") || given("environment") || from_hub(entry, name)
}

/// Whether the hub's environment has the value of variable `name`.
fn from_hub(entry: &Value, name: &str) -> bool {
    match &entry["environment_from"] {
        Value::Array(names) => names.iter().any(|listed| listed == name),
        Value::Object(names) => names.contains_key(name),
        _ => false,
    }
}

/// Takes `name` out of the variables the hub's environment gives.
fn withdraw(entry: &mut Value, name: &str) {
    match entry.get_mut("environment_from") {
        Some(Value::Array(names)) => names.retain(|listed| listed != name),
        Some(Value::Object(names)) => {
            names.remove(name);
        }
        _ => {}
    }
}

/// Changes the apps of the file and saves it when the running hub would take it. What `work` does
/// not touch stays as the operator wrote it.
fn edit(
    shared: &Shared,
    by: &By,
    what: &str,
    app: &str,
    mut names: Vec<String>,
    sent: &str,
    work: impl FnOnce(&mut Map<String, Value>) -> Result<(), Answer>,
) -> Result<(), Answer> {
    let folder = shared.state.path();
    let held = lock(shared, by, FILE, sent, || view(shared))?;
    // A change on top of a file the hub refuses would bring in what it kept out.
    let repair = |message: String| {
        coded(
            StatusCode::CONFLICT,
            Code::LocalOnly,
            &format!(
                "{} Repair the file on the hub's computer first.",
                without_folder(shared, message.trim_end_matches('.')) + "."
            ),
        )
    };
    launch_defaults::read(folder, environment_value).map_err(repair)?;
    let listed = launch_defaults::listed(folder).map_err(repair)?;
    let mut apps = match listed {
        Some(Value::Object(apps)) => apps,
        _ => Map::new(),
    };
    let before = apps.get(app).cloned().unwrap_or_default();
    work(&mut apps)?;
    // A name that was taken away without having been there went through no check.
    let after = apps.get(app).cloned().unwrap_or_default();
    names.retain(|name| has(&before, name) || has(&after, name));
    let apps = Value::Object(apps);
    launch_defaults::check(apps.clone(), environment_value).map_err(|message| {
        let sentence = without_folder(shared, message.trim_end_matches('.')) + ".";
        refusal(StatusCode::BAD_REQUEST, &sentence)
    })?;
    crate::store::write_json(&folder.join(FILE), &apps).map_err(|error| not_saved(&error))?;
    drop(held);
    shared.follow_launch_defaults();
    let keys = names.into_iter().take(MAX_KEYS).collect();
    changed(shared, by, what, keys, Detail::default().label(app));
    Ok(())
}
