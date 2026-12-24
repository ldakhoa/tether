//! Which device tokens reach which Macs, for the fleet page: `device-pools.json` with the names
//! of what its ids stand for. A change is the whole list, checked like the file. Before it is
//! saved it can be tried, which says who gains and who loses a Mac, and one that takes something
//! from somebody is saved only when that was confirmed.

use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::refusal::Code;

use super::editing::{changed, changing, flag, lock, sent_version, version, without_folder};
use super::{Answer, By, coded, not_saved, ok, only_fields, refusal, unconfirmed, unreadable};
use crate::fleet::Shared;
use crate::fleet::pools::FILE;
use crate::fleet::pools::compare::{Comparison, Rules};
use crate::journal::Detail;

/// How many names one event carries.
const MAX_KEYS: usize = 20;

const NO_FILE: &str =
    "This hub has no device pools: every device token reaches every Mac that lends devices.";

pub(super) fn read(shared: &Shared, text: bool) -> Answer {
    ok(view(shared), text, write)
}

/// The rows as the file has them, so that they can be sent back changed.
fn view(shared: &Shared) -> Value {
    shared.follow_pools();
    let version = version(shared, FILE);
    let mut view = shared.pool_choices();
    view["version"] = version.into();
    view["configured"] = shared.has_device_pools().into();
    view["pools"] = Value::Null;
    view["names"] = json!({});
    let refused = shared.pools_refused();
    match (&refused, rows(shared)) {
        // The hub goes on with the last good ones, and a file it refuses is shown to nobody: it
        // may be another file altogether.
        (Some(message), _) => view["refused"] = without_folder(shared, message).into(),
        (None, Some((pools, names))) => {
            view["pools"] = pools;
            view["names"] = names;
        }
        (None, None) => view["pools"] = json!([]),
    }
    view
}

/// The rows and the names of the file. None without a file, or when it just changed again.
fn rows(shared: &Shared) -> Option<(Value, Value)> {
    let content = std::fs::read(shared.state.path().join(FILE)).ok()?;
    match serde_json::from_slice(&content).ok()? {
        rows @ Value::Array(_) => Some((rows, json!({}))),
        Value::Object(mut file) => Some((
            file.remove("pools")?,
            file.remove("names").unwrap_or_else(|| json!({})),
        )),
        _ => None,
    }
}

fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

fn write(view: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    if view["configured"] != true {
        writeln!(out, "{NO_FILE}")?;
    }
    let called = |list: &[Value], id: &Value, unknown: &str| {
        let name =
            (list.iter().find(|entry| entry["id"] == *id)).and_then(|entry| entry["name"].as_str());
        name.map_or_else(
            || format!("{} ({unknown})", id.as_str().unwrap_or("?")),
            str::to_owned,
        )
    };
    for row in list(view, "pools") {
        let tokens: Vec<String> = (list(row, "tokens").iter())
            .map(|token| {
                let id = if token.is_object() {
                    &token["id"]
                } else {
                    token
                };
                called(list(view, "tokens"), id, "no such token")
            })
            .collect();
        writeln!(
            out,
            "{}\t{}\t{}",
            called(list(view, "macs"), &row["mac"], "no such Mac"),
            row["mode"].as_str().unwrap_or("?"),
            if tokens.is_empty() {
                "nobody".to_owned()
            } else {
                tokens.join(", ")
            }
        )?;
    }
    for problem in list(view, "problems").iter().filter_map(Value::as_str) {
        writeln!(out, "{problem}")?;
    }
    match view["refused"].as_str() {
        Some(refused) => writeln!(out, "The hub refused the changed file: {refused}"),
        None => Ok(()),
    }
}

/// The file somebody wants, and what the hub makes of it.
fn wanted(body: &Value) -> Result<(Value, Rules), Answer> {
    if !body["pools"].is_array() {
        return Err(unreadable());
    }
    let file = match &body["names"] {
        Value::Null => body["pools"].clone(),
        Value::Object(names) if names.is_empty() => body["pools"].clone(),
        Value::Object(_) => json!({"pools": body["pools"], "names": body["names"]}),
        _ => return Err(unreadable()),
    };
    // As it will be written: the hub reads no more than a certain length.
    let mut content = serde_json::to_vec_pretty(&file).map_err(|_| unreadable())?;
    content.push(b'\n');
    let rules =
        Rules::read(&content).map_err(|message| refusal(StatusCode::BAD_REQUEST, &message))?;
    Ok((file, rules))
}

pub(super) async fn set(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["version", "pools", "names", "dry_run", "yes"])?;
        let sent = sent_version(&body)?;
        let (dry, sure) = (flag(&body, "dry_run")?, flag(&body, "yes")?);
        let (file, rules) = wanted(&body)?;
        let held = lock(shared, by, FILE, &sent, || view(shared))?;
        // What the change is compared with is the file it is made to.
        shared.follow_pools();
        if let Some(refused) = shared.pools_refused() {
            let refused = without_folder(shared, &refused);
            return Err(coded(
                StatusCode::CONFLICT,
                Code::LocalOnly,
                &format!("{refused} Repair the file on the hub's computer first."),
            ));
        }
        let Comparison { changes, losses } = shared.compare_pools(&rules);
        if dry {
            let answer = json!({
                "dry_run": true, "version": sent, "changes": changes,
                "problems": shared.pool_problems(&rules),
                "losses": losses, "needs_yes": !losses.is_empty(),
            });
            return Ok(ok(answer, text, write_dry));
        }
        if !losses.is_empty() && !sure {
            return Err(unconfirmed(
                "These rules take something from somebody. Look at what, then send the same again with yes.".to_owned(),
                losses,
            ));
        }
        crate::store::write_json(&shared.state.path().join(FILE), &file)
            .map_err(|error| not_saved(&error))?;
        drop(held);
        shared.follow_pools();
        let macs: Vec<String> = (changes.iter())
            .filter_map(|change| change["host"].as_str())
            .take(MAX_KEYS)
            .map(str::to_owned)
            .collect();
        changed(shared, by, "device-pools-set", macs, Detail::default());
        Ok(read(shared, text))
    })
    .await
}

fn write_dry(answer: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    if list(answer, "changes").is_empty() {
        writeln!(out, "These rules change nothing for anybody.")?;
    }
    for change in list(answer, "changes") {
        let named = |field: &str| {
            let names: Vec<&str> = (list(change, field).iter())
                .map(|token| token["name"].as_str().unwrap_or("?"))
                .collect();
            if names.is_empty() {
                "nobody".to_owned()
            } else {
                names.join(", ")
            }
        };
        writeln!(
            out,
            "{}: gained by {}; lost by {}",
            change["name"].as_str().unwrap_or("?"),
            named("gained"),
            named("lost")
        )?;
        if let Some(people) = change["people"].as_str() {
            writeln!(out, "  {people}")?;
        }
    }
    for problem in list(answer, "problems").iter().filter_map(Value::as_str) {
        writeln!(out, "{problem}")?;
    }
    Ok(())
}
