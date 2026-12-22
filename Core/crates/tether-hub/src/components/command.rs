//! `tether-hub component`: asks the running hub through its private socket, waits for every
//! chosen Mac and says how each one ended. The work belongs to the Macs, so it goes on when this
//! command is stopped.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use tether_components::{Action, Component, Platform, Row, parse_limit};
use tether_hub_link::refusal::Code;
use tokio::time::Instant;

use super::Ask;
use crate::status::{self, AskError};

/// The command's options beside `--json` and the settings, and whether each takes a value.
pub const OPTIONS: &[(&str, bool)] = &[
    ("host", true),
    ("all-hosts", false),
    ("platform", true),
    ("tag", true),
    ("timeout", true),
    ("dry-run", false),
    ("yes", false),
];

const POLL: Duration = Duration::from_secs(1);
/// How long a Mac whose connection dropped may take to come back and report.
const GRACE: Duration = Duration::from_secs(60);
/// How often the hub may fail to answer in a row before the command gives up on it.
const MISSED: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentCommand {
    pub ask: Ask,
}

impl ComponentCommand {
    /// Reads the words after `component`, options included.
    pub fn parse(words: &[&str]) -> Result<Self, String> {
        let mut plain = Vec::new();
        let mut given: Vec<(&str, &str)> = Vec::new();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            let Some(name) = word.strip_prefix("--") else {
                plain.push(word);
                continue;
            };
            let (name, takes) = OPTIONS
                .iter()
                .find(|(option, _)| *option == name)
                .ok_or_else(|| format!("Unknown option {word}."))?;
            let value = if *takes {
                words
                    .next()
                    .ok_or_else(|| format!("{word} needs a value."))?
            } else {
                ""
            };
            if *name != "host" && given.iter().any(|(option, _)| option == name) {
                return Err(format!("Give {word} once."));
            }
            given.push((name, value));
        }
        let (action, platform, version, allowed): (_, _, _, &[&str]) = match plain.as_slice() {
            ["list"] => (Action::List, None, None, &["platform", "host", "all-hosts"]),
            ["install", platform, version] => (
                Action::Install,
                Some(*platform),
                Some(*version),
                &["host", "all-hosts", "tag", "timeout"],
            ),
            ["remove", platform, version] => (
                Action::Remove,
                Some(*platform),
                Some(*version),
                &["host", "all-hosts", "tag", "dry-run", "yes"],
            ),
            _ => {
                return Err(
                    "component takes list, install ios <version>, install android <level>, \
                     remove ios <version> or remove android <level>."
                        .into(),
                );
            }
        };
        if let Some((name, _)) = given.iter().find(|(name, _)| !allowed.contains(name)) {
            return Err(format!("--{name} does not go with component {}.", plain[0]));
        }
        let value = |name: &str| given.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        let has = |name: &str| value(name).is_some();
        let platform = platform.or(value("platform"));
        let checked = platform
            .map(|word| Platform::parse(word).ok_or("Give the platform as ios or android."))
            .transpose()?;
        let tag = value("tag");
        if let (Some(platform), Some(version)) = (checked, version) {
            Component::parse(platform, version, tag).map_err(|reason| {
                format!(
                    "{} An iOS version looks like 26.0, an Android API level like 35.",
                    reason.sentence()
                )
            })?;
        }
        let hosts: Vec<String> = given
            .iter()
            .filter(|(name, _)| *name == "host")
            .map(|(_, value)| (*value).to_owned())
            .collect();
        if has("all-hosts") && !hosts.is_empty() {
            return Err("Choose Macs with --host or all of them with --all-hosts.".into());
        }
        // A list changes nothing, so it covers the fleet unless told otherwise.
        let all_hosts = has("all-hosts") || (action == Action::List && hosts.is_empty());
        if !all_hosts && hosts.is_empty() {
            return Err("Name the Macs with --host <name>, or give --all-hosts.".into());
        }
        let seconds = value("timeout")
            .map(|text| {
                parse_limit(text)
                    .ok_or("--timeout expects a time from 5m to 6h, such as 20m or 2h.")
            })
            .transpose()?;
        if has("dry-run") && has("yes") {
            return Err("Choose --dry-run or --yes.".into());
        }
        if action == Action::Remove && !has("dry-run") && !has("yes") {
            return Err("Removing needs --yes. See what would happen with --dry-run first.".into());
        }
        Ok(Self {
            ask: Ask {
                action,
                platform: platform.map(str::to_owned),
                version: version.map(str::to_owned),
                tag: tag.map(str::to_owned),
                hosts,
                all_hosts,
                seconds,
                dry_run: has("dry-run"),
            },
        })
    }

    /// Asks, waits and writes. An error unless every chosen Mac ended as asked.
    pub(crate) async fn run(
        &self,
        folder: &Path,
        json_output: bool,
        out: &mut impl Write,
    ) -> Result<(), String> {
        let body = Bytes::from(serde_json::to_vec(&self.ask).map_err(|e| e.to_string())?);
        let (status, mut view) = match status::request(folder, Method::POST, "/v1/components", body)
            .await
        {
            Ok(answer) => answer,
            Err(AskError::NotRunning(_)) => {
                return Err(format!(
                    "No hub runs with the state folder {}. The Macs answer only a running hub.",
                    folder.display()
                ));
            }
            Err(AskError::Failed(why)) => {
                return Err(format!(
                    "The hub did not answer: {why}. It may have passed the request on; see component list."
                ));
            }
        };
        if !status.is_success() {
            return Err(match view["error"].as_str() {
                // What a hub from before this command says to every address it does not know.
                Some("Nothing here.") | None => {
                    "The running hub is older than this command. Restart it with this version."
                        .into()
                }
                Some(sentence) => sentence.to_owned(),
            });
        }
        if self.ask.action == Action::Install {
            eprintln!("The Macs work on their own; this command only waits for them.");
        }
        let route = format!("/v1/components/{}", view["id"].as_str().unwrap_or_default());
        let mut told = HashMap::new();
        let mut missed = 0;
        let mut lost_since: Option<Instant> = None;
        loop {
            for line in progress(&view, &mut told) {
                eprintln!("{line}");
            }
            if settled(&view) {
                let may_return = hosts(&view)
                    .iter()
                    .any(|host| host["code"] == Code::OutcomeUnknown.word());
                let since = *lost_since.get_or_insert_with(Instant::now);
                if !may_return || self.ask.action == Action::List || since.elapsed() >= GRACE {
                    break;
                }
            } else {
                lost_since = None;
            }
            tokio::time::sleep(POLL).await;
            match status::request(folder, Method::GET, &route, Bytes::new()).await {
                Ok((StatusCode::OK, next)) => {
                    view = next;
                    missed = 0;
                }
                Ok(_) => {
                    return Err(
                        "The hub started again and no longer knows this request. The Macs go on \
                         with it; see component list."
                            .into(),
                    );
                }
                Err(_) if missed < MISSED => missed += 1,
                Err(_) => {
                    return Err(
                        "The hub stopped answering. The Macs go on with the request; see \
                         component list when it runs again."
                            .into(),
                    );
                }
            }
        }
        if json_output {
            let text = serde_json::to_string_pretty(&view).map_err(|e| e.to_string())?;
            writeln!(out, "{text}").map_err(|e| e.to_string())?;
        } else {
            let settings = if self.ask.action == Action::List {
                status::query(folder, "/v1/components").await.ok()
            } else {
                None
            };
            write(&view, settings.as_ref(), out).map_err(|e| e.to_string())?;
        }
        verdict(&view)
    }
}

fn hosts(view: &Value) -> &[Value] {
    view["hosts"].as_array().map_or(&[], Vec::as_slice)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn settled(view: &Value) -> bool {
    view["settled"] != json!(false)
}

/// A line for each Mac whose phase changed or that is ten percent further.
fn progress(view: &Value, told: &mut HashMap<String, (String, u64)>) -> Vec<String> {
    let mut lines = Vec::new();
    for host in hosts(view).iter().filter(|h| h["result"] == "working") {
        let phase = match text(host, "phase") {
            "waiting" => "waiting for another installation",
            "joined" => "already being installed, waiting for it",
            "downloading" => "downloading",
            "installing" => "installing",
            "removing" => "removing",
            _ => continue,
        };
        let percent = host["percent"].as_u64();
        let now = (phase.to_owned(), percent.unwrap_or(0) / 10);
        if told.insert(text(host, "id").to_owned(), now.clone()) != Some(now) {
            let percent = percent.map(|p| format!(" {p}%")).unwrap_or_default();
            lines.push(format!("{}: {phase}{percent}", text(host, "name")));
        }
    }
    lines
}

/// Whether a Mac ended the way the request wanted.
fn good(host: &Value) -> bool {
    matches!(
        text(host, "result"),
        "installed" | "already_installed" | "removed" | "not_installed" | "would_remove" | "listed"
    )
}

fn verdict(view: &Value) -> Result<(), String> {
    let hosts = hosts(view);
    let bad = hosts.iter().filter(|host| !good(host)).count();
    if bad == 0 {
        return Ok(());
    }
    let what = match view["action"].as_str() {
        Some("install") => "do not have it installed",
        Some("remove") => "did not remove it",
        _ => "did not answer with a list",
    };
    Err(format!("{bad} of {} Macs {what}.", hosts.len()))
}

fn write(view: &Value, overview: Option<&Value>, out: &mut impl Write) -> std::io::Result<()> {
    if let Some(overview) = overview {
        let settings = &overview["settings"];
        writeln!(
            out,
            "Installs through this hub: {} (iOS: {}, Android: {})",
            text(settings, "installs"),
            text(settings, "ios"),
            text(settings, "android")
        )?;
    }
    for host in hosts(view) {
        let name = text(host, "name");
        let message = host["message"].as_str();
        let done = match text(host, "result") {
            "installed" => "installed",
            "already_installed" => "already installed",
            "removed" => "removed",
            "not_installed" => "not installed, nothing to remove",
            "would_remove" => "would be removed",
            "listed" => {
                list(host, overview, out)?;
                continue;
            }
            "refused" if host["by"] == "hub" => "refused by the hub's settings",
            other => other,
        };
        match message {
            Some(message) => writeln!(out, "{name}: {done}. {message}")?,
            None => writeln!(out, "{name}: {done}")?,
        }
    }
    Ok(())
}

fn list(host: &Value, overview: Option<&Value>, out: &mut impl Write) -> std::io::Result<()> {
    let policy = overview
        .and_then(|all| {
            hosts(all).iter().find(|other| other["id"] == host["id"])?["installs"].as_str()
        })
        .map(|policy| format!(" (installs: {policy})"))
        .unwrap_or_default();
    writeln!(out, "{}{policy}", text(host, "name"))?;
    let rows: Vec<Row> = serde_json::from_value(host["components"].clone()).unwrap_or_default();
    for row in &rows {
        writeln!(out, "  {row}")?;
    }
    if rows.is_empty() {
        writeln!(out, "  None installed.")?;
    }
    for platform in host["unavailable"].as_array().into_iter().flatten() {
        let name = if platform == "ios" { "iOS" } else { "Android" };
        writeln!(out, "  {name}: its tools are missing or do not answer.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &str) -> Result<Ask, String> {
        let words: Vec<&str> = words.split_whitespace().collect();
        ComponentCommand::parse(&words).map(|command| command.ask)
    }

    #[test]
    fn the_words_become_one_checked_request() {
        let ask = parse("install ios 26.0 --host studio --host mini --timeout 1h").unwrap();
        assert_eq!((ask.action, ask.seconds), (Action::Install, Some(3600)));
        assert_eq!(ask.hosts, ["studio", "mini"]);
        let ask = parse("list --platform android").unwrap();
        assert!(ask.all_hosts && ask.platform.as_deref() == Some("android"));
        assert!(
            parse("remove android 35 --tag default --all-hosts --dry-run")
                .unwrap()
                .dry_run
        );
        for (words, says) in [
            ("", "component takes"),
            ("install ios", "component takes"),
            ("install watchos 11 --all-hosts", "ios or android"),
            ("install ios 26.0", "--all-hosts"),
            ("install ios 26.0 --host a --all-hosts", "Choose Macs"),
            ("install ios 26;x --all-hosts", "looks like"),
            ("install ios ../26 --all-hosts", "looks like"),
            ("install android 35 --tag evil --all-hosts", "looks like"),
            ("install android 35 --all-hosts --timeout 1m", "5m to 6h"),
            ("install android 35 --all-hosts --yes", "--yes does not go"),
            (
                "install android 35 --all-hosts --accept-android-licenses",
                "Unknown option",
            ),
            ("remove ios 26.0 --all-hosts", "--yes"),
            ("remove ios 26.0 --all-hosts --yes --dry-run", "Choose"),
            ("list --tag default", "does not go"),
            ("list --host", "needs a value"),
        ] {
            let said = parse(words).unwrap_err();
            assert!(said.contains(says), "{words}: {said}");
        }
    }

    /// Ten Macs with every kind of end: the status is a success only when each has it.
    #[test]
    fn one_mac_without_it_makes_the_whole_command_fail() {
        let host = |result: &str| json!({"name": result, "result": result, "message": "Why."});
        let view = |results: &[&str]| {
            json!({"action": "install", "settled": true,
                   "hosts": results.iter().map(|r| host(r)).collect::<Vec<_>>()})
        };
        let mut results = vec!["installed"; 6];
        results.push("already_installed");
        assert_eq!(verdict(&view(&results)), Ok(()));
        for bad in [
            "refused", "failed", "skipped", "unknown", "working", "newer",
        ] {
            let mut mixed = results.clone();
            mixed.push(bad);
            assert_eq!(
                verdict(&view(&mixed)).unwrap_err(),
                "1 of 8 Macs do not have it installed."
            );
        }
        let mut out = Vec::new();
        write(&view(&["installed", "refused", "unknown"]), None, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("refused: refused. Why.\n"), "{text}");
    }
}
