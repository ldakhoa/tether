//! `tether-hub host update`: asks the running hub through its private socket and says how each
//! Mac came out. The hub goes through the Macs, so it goes on when this command is stopped.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, StatusCode};
use serde_json::Value;
use tether_update::{Stage, Version};

use super::Ask;
use crate::status::{self, AskError};

/// The command's options beside `--json` and the settings, and whether each takes a value.
pub const OPTIONS: &[(&str, bool)] = &[
    ("all", false),
    ("version", true),
    ("now", false),
    ("detach", false),
];

const POLL: Duration = Duration::from_secs(1);
/// How often the hub may fail to answer in a row before the command gives up on it.
const MISSED: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateCommand {
    pub ask: Ask,
    /// Do not wait for the Macs.
    pub detach: bool,
}

impl UpdateCommand {
    /// Reads the words after `host update`, options included. Each other word names a host.
    pub fn parse(words: &[&str]) -> Result<Self, String> {
        let mut command = Self {
            ask: Ask::default(),
            detach: false,
        };
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            match word {
                "--all" => command.ask.all_hosts = true,
                "--now" => command.ask.now = true,
                "--detach" => command.detach = true,
                "--version" => {
                    let text = words.next().ok_or("--version needs a value.")?;
                    let version = Version::parse(text)
                        .ok_or("--version takes a released version, such as 1.2.3.")?;
                    if command.ask.version.replace(version).is_some() {
                        return Err("Give --version once.".into());
                    }
                }
                _ if word.starts_with("--") => return Err(format!("Unknown option {word}.")),
                _ => command.ask.hosts.push(word.to_owned()),
            }
        }
        if command.ask.all_hosts != command.ask.hosts.is_empty() {
            return Err("Name the hosts to update, or give --all.".into());
        }
        Ok(command)
    }

    /// Asks, waits and writes. An error unless every chosen machine runs the version, or a newer one.
    pub(crate) async fn run(
        &self,
        folder: &Path,
        json_output: bool,
        out: &mut impl Write,
    ) -> Result<(), String> {
        let body = Bytes::from(serde_json::to_vec(&self.ask).map_err(|e| e.to_string())?);
        let (status, mut view) = match status::request(folder, Method::POST, "/v1/updates", body)
            .await
        {
            Ok(answer) => answer,
            Err(AskError::NotRunning(_)) => {
                return Err(format!(
                    "No hub runs with the state folder {}. Start the hub before requesting updates.",
                    folder.display()
                ));
            }
            Err(AskError::Failed(why)) => {
                return Err(format!(
                    "The hub did not answer: {why}. It may have started the updates; see status."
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
        if self.detach {
            let written = if json_output {
                writeln!(out, "{view:#}")
            } else {
                writeln!(
                    out,
                    "The hub updates {} to {}, one after the other. See status for how far it is.",
                    count(hosts(&view).len()),
                    text(&view, "version")
                )
            };
            return written.map_err(|e| e.to_string());
        }
        eprintln!("The hub goes on with this when the command is stopped.");
        let route = format!("/v1/updates/{}", text(&view, "id"));
        let mut told = HashMap::new();
        let mut missed = 0;
        loop {
            for line in progress(&view, &mut told) {
                eprintln!("{line}");
            }
            if view["settled"] == true {
                break;
            }
            tokio::time::sleep(POLL).await;
            match status::request(folder, Method::GET, &route, Bytes::new()).await {
                Ok((StatusCode::OK, next)) => {
                    view = next;
                    missed = 0;
                }
                Ok(_) => {
                    return Err(
                        "The hub started again and no longer knows this request. The current machine \
                         continues its update. The hub has not asked the others. See status."
                            .into(),
                    );
                }
                Err(_) if missed < MISSED => missed += 1,
                Err(_) => {
                    return Err(
                        "The hub stopped answering. The current machine continues its update. \
                         See status when the hub runs again."
                            .into(),
                    );
                }
            }
        }
        let written = if json_output {
            writeln!(out, "{view:#}")
        } else {
            write(&view, out)
        };
        written.map_err(|e| e.to_string())?;
        verdict(&view)
    }
}

fn hosts(view: &Value) -> &[Value] {
    view["hosts"].as_array().map_or(&[], Vec::as_slice)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// Who a row is about: a Mac, or the workers of one machine.
fn names(host: &Value) -> String {
    match host["workers"].as_array().map(Vec::as_slice) {
        None | Some([]) => text(host, "name").to_owned(),
        Some(workers) => {
            let names: Vec<_> = workers.iter().map(|worker| text(worker, "name")).collect();
            names.join(", ")
        }
    }
}

fn count(machines: usize) -> String {
    match machines {
        1 => "one machine".to_owned(),
        _ => format!("{machines} machines"),
    }
}

fn stage(value: &Value) -> Option<Stage> {
    serde_json::from_value(value["stage"].clone()).ok()
}

/// A line for each machine that works and went on to another stage.
fn progress(view: &Value, told: &mut HashMap<String, Option<Stage>>) -> Vec<String> {
    let mut lines = Vec::new();
    for host in hosts(view).iter().filter(|h| h["result"] == "working") {
        let stage = stage(host);
        if told.insert(text(host, "id").to_owned(), stage) != Some(stage) {
            let doing = stage.map_or("asked to update", Stage::spoken);
            lines.push(format!("{}: {doing}", names(host)));
        }
    }
    lines
}

/// Whether a machine ended with the version, or a newer one.
fn good(host: &Value) -> bool {
    matches!(text(host, "result"), "updated" | "current" | "newer")
}

fn verdict(view: &Value) -> Result<(), String> {
    let hosts = hosts(view);
    let bad = hosts.iter().filter(|host| !good(host)).count();
    if bad == 0 {
        return Ok(());
    }
    if hosts.len() == 1 {
        return Err(format!(
            "This machine does not run {} now.",
            text(view, "version")
        ));
    }
    Err(format!(
        "{bad} of {} {} not run {} now.",
        count(hosts.len()),
        if bad == 1 { "does" } else { "do" },
        text(view, "version")
    ))
}

/// How each machine of a request came out, a line for each.
pub(crate) fn write(view: &Value, out: &mut impl Write) -> std::io::Result<()> {
    let version = text(view, "version");
    for host in hosts(view) {
        let done = match text(host, "result") {
            "updated" => format!("updated from {} to {version}.", text(host, "from")),
            "current" => format!("runs {version} already."),
            "newer" => format!("runs a newer version than {version} already."),
            "not_started" => "not started, because the update before it did not succeed.".into(),
            "failed" => {
                let stage = stage(host).unwrap_or_default();
                let mut done = format!("failed ({}). {}", stage.word(), text(host, "message"));
                if host["down"] != true {
                    done += &format!(" The machine runs {} as before.", text(host, "from"));
                }
                done
            }
            other => format!("{other}. {}", text(host, "message")),
        };
        let shared = if host["shared_installation"] == true {
            " Their supervisors run from one installation, so it was updated once."
        } else {
            ""
        };
        writeln!(out, "{}: {done}{shared}", names(host))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(words: &[&str]) -> Result<UpdateCommand, String> {
        UpdateCommand::parse(words)
    }

    #[test]
    fn the_words_name_macs_and_a_version_and_nothing_else() {
        let command = parse(&["Studio Mac", "mini", "--version", "0.8.0", "--now"]).unwrap();
        assert_eq!(command.ask.hosts, ["Studio Mac", "mini"]);
        assert_eq!(command.ask.version, Version::parse("0.8.0"));
        assert!(command.ask.now && !command.ask.all_hosts && !command.detach);
        assert!(parse(&["--all", "--detach"]).unwrap().detach);
        for (words, says) in [
            (&[][..], "Name the hosts"),
            (&["mini", "--all"], "Name the hosts"),
            (&["mini", "--version"], "needs a value"),
            (&["mini", "--version", "latest"], "such as 1.2.3"),
            (&["mini", "--version", "0.8.0;id"], "such as 1.2.3"),
            (
                &["mini", "--version", "0.8.0", "--version", "0.8.1"],
                "once",
            ),
            (&["mini", "--registry"], "Unknown option"),
            (&["mini", "--package"], "Unknown option"),
        ] {
            let said = parse(words).unwrap_err();
            assert!(said.contains(says), "{words:?}: {said}");
        }
    }

    #[test]
    fn a_mac_without_the_version_makes_the_command_fail_and_says_what_runs() {
        let host = |name: &str, result: &str, more: Value| {
            let mut host = json!({"id": name, "name": name, "result": result});
            for (key, value) in more.as_object().unwrap() {
                host[key] = value.clone();
            }
            host
        };
        let good = [
            host("a", "updated", json!({"from": "0.7.0"})),
            host("b", "current", json!({})),
            host("c", "newer", json!({})),
        ];
        let mut view = json!({"version": "0.8.0", "settled": true, "hosts": good});
        assert_eq!(verdict(&view), Ok(()));
        for (result, more) in [
            (
                "failed",
                json!({"from": "0.7.0", "stage": "restarting", "message": "Why.", "down": false}),
            ),
            ("skipped", json!({"message": "Why."})),
            ("refused", json!({"message": "Why."})),
            ("unknown", json!({"message": "Why."})),
            ("not_started", json!({})),
        ] {
            let mut hosts = good.to_vec();
            hosts.push(host("d", result, more));
            view["hosts"] = json!(hosts);
            assert_eq!(
                verdict(&view).unwrap_err(),
                "1 of 4 machines does not run 0.8.0 now."
            );
        }
        view["hosts"] = json!([
            host(
                "d",
                "failed",
                json!({"from": "0.7.0", "stage": "restarting", "message": "Why.", "down": false})
            ),
            host("e", "not_started", json!({})),
        ]);
        let mut out = Vec::new();
        write(&view, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "d: failed (restarting). Why. The machine runs 0.7.0 as before.\n\
             e: not started, because the update before it did not succeed.\n"
        );
    }

    #[test]
    fn a_machine_is_one_line_with_the_names_of_its_workers() {
        let workers = json!([{"id": "a", "name": "rack-1"}, {"id": "b", "name": "rack-2"}]);
        let mut view = json!({"version": "0.8.0", "hosts": [
            {"id": "a", "name": "rack-1", "result": "working", "workers": workers}]});
        let mut told = HashMap::new();
        assert_eq!(
            progress(&view, &mut told),
            ["rack-1, rack-2: asked to update"]
        );
        view["hosts"][0]["result"] = json!("updated");
        view["hosts"][0]["from"] = json!("0.7.0");
        view["hosts"][0]["shared_installation"] = json!(true);
        let mut out = Vec::new();
        write(&view, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "rack-1, rack-2: updated from 0.7.0 to 0.8.0. Their supervisors run from one \
             installation, so it was updated once.\n"
        );
    }

    #[test]
    fn a_failed_worker_update_reports_the_machine_and_the_version_kept() {
        let view = json!({"version": "0.8.1", "hosts": [{
            "name": "rack-1", "workers": [{"name": "rack-1"}, {"name": "rack-2"}],
            "result": "failed", "from": "0.8.0", "stage": "restarting",
            "message": "The new version did not start.", "down": false
        }]});
        let mut out = Vec::new();
        write(&view, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "rack-1, rack-2: failed (restarting). The new version did not start. \
             The machine runs 0.8.0 as before.\n"
        );
        assert_eq!(
            verdict(&view).unwrap_err(),
            "This machine does not run 0.8.1 now."
        );
    }

    #[test]
    fn each_stage_is_said_once() {
        let mut told = HashMap::new();
        let mut view = json!({"hosts": [{"id": "a", "name": "Mini", "result": "working"},
                                        {"id": "b", "name": "Studio", "result": "waiting"}]});
        assert_eq!(progress(&view, &mut told), ["Mini: asked to update"]);
        assert!(progress(&view, &mut told).is_empty());
        view["hosts"][0]["stage"] = json!("installing");
        assert_eq!(progress(&view, &mut told), ["Mini: installing"]);
        assert!(progress(&view, &mut told).is_empty());
    }
}
