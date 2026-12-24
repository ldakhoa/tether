//! The hub's settings on the fleet page: read with what each one takes, and changed as
//! `tether hub config set` changes them.
//!
//! Only what a running hub applies at once can be changed here, and nothing that names a path, an
//! address or a program on the hub's computer. Three settings that say what may be done from
//! another computer can be turned off here and not on again.

use std::collections::BTreeMap;
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::refusal::Code;

use super::editing::{self, changing, flag, object, sent_version, without_folder};
use super::{Answer, By, coded, not_saved, ok, only_fields, refusal, unreadable};
use crate::fleet::Shared;
use crate::journal::Detail;
use crate::settings::{self, Closed, FILE, Setting};
use crate::store::write_json;

/// The longest value a setting is given here.
const MAX_VALUE: usize = 1024;

/// What only the hub's own computer can do, with the command there and the reason. The page shows
/// it beside the settings, so that nobody looks for a switch that is not there. The table in
/// docs/fleet-hub.md is compared with this one.
pub(super) const AT_THE_HUB: &[(&str, &str, &str)] = &[
    (
        "Set up the hub and its first administrator",
        "tether hub init",
        "Nobody can sign in before.",
    ),
    (
        "Change addresses, proxies and folders",
        "tether hub config set public-origin <address>",
        "A mistake would lock everyone out, and it takes a restart.",
    ),
    (
        "Get, renew or replace the certificate",
        "tether hub access renew",
        "It uses private keys and the DNS provider's credentials.",
    ),
    (
        "Choose the program that decides on new claims",
        "tether hub config set admission-command <path>",
        "It runs on the hub's computer as the hub's user.",
    ),
    (
        "Trust a sign-in proxy",
        "tether hub sign-in-proxy check",
        "Whoever changes its rules decides who anyone is.",
    ),
    (
        "Send mail",
        "TETHER_HUB_SMTP_CONFIG",
        "It needs the mail server's password.",
    ),
    (
        "Send alerts to a private address",
        "tether hub alerts check",
        "It would let the page reach the network behind the hub.",
    ),
    (
        "Give a person another email address",
        "tether hub account email <old> <new>",
        "Whoever has the address can set a new password.",
    ),
    (
        "Turn on administrator tokens, command line sign-in or changes on this page",
        "tether hub config set web-administration on",
        "Whoever stole a session could undo what protects against it.",
    ),
];

/// Every setting as it is in force, with what it takes and whether it can be changed here.
pub(super) fn read(shared: &Shared) -> Value {
    // The version first: a file that changes in between has another one by the next change.
    let version = editing::version(shared, FILE);
    shared.follow_settings();
    let mut view = shared.settings_view();
    shared.follow_pools();
    if let Some(refused) = shared.pools_refused()
        && let Some(row) = (view["settings"].as_array_mut().into_iter().flatten())
            .find(|row| row["key"] == crate::fleet::pools::FILE)
    {
        // The rules it had stay in force.
        row["refused"] = without_folder(shared, &refused).into();
    }
    view["version"] = version.into();
    view["at_the_hub"] = (AT_THE_HUB.iter())
        .map(|(ability, command, why)| json!({"ability": ability, "command": command, "why": why}))
        .collect::<Vec<_>>()
        .into();
    view
}

/// Changes the settings that `set` names, all of them or none.
pub(super) async fn set(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    let wanted = match Wanted::read(&body) {
        Ok(wanted) => wanted,
        Err(refused) => return refused,
    };
    changing(shared, by, move |shared, by| {
        wanted.apply(shared, by).map(|view| {
            ok(view, text, |view, out| {
                if view["dry_run"] == true {
                    write_plan(view, out)
                } else {
                    settings::write_view(view, out)
                }
            })
        })
    })
    .await
}

fn write_plan(view: &Value, out: &mut Vec<u8>) -> std::io::Result<()> {
    use std::io::Write;
    for change in view["changes"].as_array().into_iter().flatten() {
        let text = |name: &str| change[name].as_str().unwrap_or("default").to_owned();
        let key = change["key"].as_str().unwrap_or_default();
        writeln!(out, "{key}: {} -> {}", text("from"), text("to"))?;
    }
    Ok(())
}

struct Wanted {
    version: String,
    /// The settings with their new values; none takes one out of the file.
    set: Vec<(&'static Setting, Option<String>)>,
    dry_run: bool,
    yes: bool,
}

/// A refusal that names the setting it is about.
fn about(key: &str, (status, mut answer): Answer) -> Answer {
    answer["key"] = key.into();
    (status, answer)
}

impl Wanted {
    fn read(body: &Value) -> Result<Self, Answer> {
        only_fields(body, &["version", "set", "dry_run", "yes"])?;
        let version = sent_version(body)?;
        let fields = object(body, "set")?
            .filter(|fields| !fields.is_empty())
            .ok_or_else(unreadable)?;
        let mut set = Vec::new();
        for (key, value) in fields {
            let Some(setting) = settings::find(key) else {
                return Err(refusal(
                    StatusCode::BAD_REQUEST,
                    "There is no such setting. Reading the settings lists them.",
                ));
            };
            let value = match value {
                Value::Null => None,
                Value::Number(number) if number.is_u64() => Some(number.to_string()),
                Value::String(text)
                    if text.len() <= MAX_VALUE && !text.chars().any(char::is_control) =>
                {
                    Some(text.trim().to_owned())
                }
                _ => return Err(about(setting.key, unreadable())),
            };
            set.push((setting, value));
        }
        Ok(Self {
            version,
            set,
            dry_run: flag(body, "dry_run")?,
            yes: flag(body, "yes")?,
        })
    }

    fn apply(self, shared: &Arc<Shared>, by: &By) -> Result<Value, Answer> {
        let lock = editing::lock(shared, by, FILE, &self.version, || read(shared))?;
        for (setting, value) in &self.set {
            // The value is checked first where it is given, so that one refusal does not hide
            // the other: what is closed stays closed whatever the value is.
            if let Some(closed) = shared.setting_closed(setting) {
                return Err(about(setting.key, closed_answer(setting, closed)));
            }
            if let Some(value) = value {
                (setting.check)(value, setting.key).map_err(|sentence| {
                    let sentence = tether_hub_link::settings::sentence(&sentence);
                    about(setting.key, refusal(StatusCode::BAD_REQUEST, &sentence))
                })?;
            }
        }
        let mut refused = None;
        let mut changes = Vec::new();
        let mut unsaved = None;
        let dry_run = self.dry_run;
        let written = settings::update_locked(
            &shared.state,
            &lock,
            |values| {
                self.change(values)
                    .map(|made| changes = made)
                    .map_err(|answer| {
                        refused = Some(answer);
                        String::new()
                    })
            },
            |path, value| {
                if dry_run {
                    return Ok(());
                }
                write_json(path, value).inspect_err(|error| unsaved = Some(error.to_string()))
            },
        );
        drop(lock);
        if let Some(refused) = refused {
            return Err(refused);
        }
        if let Some(cause) = unsaved {
            return Err(not_saved(&cause));
        }
        // What is left is about the values together, or about the file as somebody else wrote it.
        written.map_err(|message| {
            let sentence = tether_hub_link::settings::sentence(&without_folder(shared, &message));
            refusal(StatusCode::BAD_REQUEST, &sentence)
        })?;
        if self.dry_run {
            return Ok(json!({"dry_run": true, "version": self.version, "changes": changes}));
        }
        shared.follow_settings();
        if !changes.is_empty() {
            let keys = (changes.iter())
                .filter_map(|change| change["key"].as_str().map(str::to_owned))
                .collect();
            editing::changed(shared, by, "settings", keys, Detail::default());
        }
        Ok(read(shared))
    }

    /// Puts the new values among those of the file and says what became different.
    fn change(&self, values: &mut BTreeMap<String, String>) -> Result<Vec<Value>, Answer> {
        let mut changes = Vec::new();
        let mut turned_off = Vec::new();
        for (setting, wanted) in &self.set {
            let before = values.get(setting.key).cloned();
            if setting.off_only {
                let on = |value: Option<&String>| {
                    (value.map_or(setting.default, String::as_str)).eq_ignore_ascii_case("on")
                };
                match (on(before.as_ref()), on(wanted.as_ref())) {
                    (false, true) => {
                        return Err(about(
                            setting.key,
                            closed_answer(setting, Closed::LocalOnly),
                        ));
                    }
                    (true, false) => turned_off.push(setting.key.to_owned()),
                    _ => {}
                }
            }
            if before == *wanted {
                continue;
            }
            changes.push(json!({"key": setting.key, "from": before, "to": wanted}));
            match wanted {
                Some(text) => values.insert(setting.key.to_owned(), text.clone()),
                None => values.remove(setting.key),
            };
        }
        if !turned_off.is_empty() && !self.yes && !self.dry_run {
            return Err(super::unconfirmed(
                "This can be turned on again only on the hub's own computer. Send yes to turn it off.".into(),
                turned_off,
            ));
        }
        Ok(changes)
    }
}

fn closed_answer(setting: &Setting, closed: Closed) -> Answer {
    let key = setting.key;
    let (status, why) = match closed {
        Closed::LocalOnly if setting.off_only => (
            StatusCode::FORBIDDEN,
            format!(
                "“{key}” can be turned off here and on only on the hub's own computer: tether hub config set {key} on"
            ),
        ),
        Closed::LocalOnly => (
            StatusCode::FORBIDDEN,
            format!(
                "“{key}” is changed on the hub's own computer only: tether hub config set {key} <value>"
            ),
        ),
        Closed::Restart => (
            StatusCode::CONFLICT,
            format!(
                "“{key}” applies when the hub starts again, so it is changed on the hub's own computer: tether hub config set {key} <value>"
            ),
        ),
        Closed::Pinned(source) => (
            StatusCode::CONFLICT,
            format!(
                "“{key}” was given to the hub as {}, which the settings file does not change. Take it away there first.",
                if source == settings::Source::Variable {
                    "a variable"
                } else {
                    "an option"
                }
            ),
        ),
    };
    coded(status, Code::LocalOnly, &why)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUIDE: &str = include_str!("../../../../../docs/fleet-hub.md");

    #[test]
    fn the_guide_and_the_page_name_the_same_things_that_stay_on_the_hubs_computer() {
        let documented: Vec<[&str; 3]> = GUIDE
            .split_once("| What | Command or variable | Why not on the page |")
            .expect("fleet-hub.md has the table of what stays at the hub")
            .1
            .lines()
            .skip(2)
            .take_while(|line| line.starts_with('|'))
            .map(|line| {
                let mut cells = line.split('|').skip(1).map(str::trim);
                let mut cell = || cells.next().unwrap_or_default();
                [cell(), cell().trim_matches('`'), cell()]
            })
            .collect();
        let shown: Vec<[&str; 3]> = (AT_THE_HUB.iter())
            .map(|(ability, command, why)| [*ability, *command, *why])
            .collect();
        assert_eq!(documented, shown);
    }
}
