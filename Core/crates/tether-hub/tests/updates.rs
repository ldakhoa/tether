//! `tether-hub host update` with a real hub, the real link messages and the real program. The
//! Macs speak the link by hand and only say that they updated.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{Fleet, eventually};
use tether_hub_link::protocol::{CONTROL_PATH, FEATURE_UPDATES, HostMessage, PROTOCOL_VERSION};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// The hub's version, which is what `host update` installs unless told otherwise.
const HUB: &str = env!("CARGO_PKG_VERSION");
/// What the Macs run before.
const OLD: &str = "0.0.1";

/// What happened on the Macs, in order.
type Log = Arc<Mutex<Vec<String>>>;

/// How a Mac takes a request.
#[derive(Clone, Copy)]
enum Answers {
    Updates,
    Fails,
    Refuses,
}

fn report(allowed: bool, machine: Option<&str>, more: Value) -> Message {
    let mut report = json!({"allowed": allowed, "machine": machine});
    for (key, value) in more.as_object().unwrap() {
        report[key] = value.clone();
    }
    let report = HostMessage::Updates(serde_json::from_value(report).unwrap());
    Message::text(serde_json::to_string(&report).unwrap())
}

/// What the Mac reports, one after the other, about the request it was sent.
fn reports(request: &Value, machine: Option<&str>, answers: Answers) -> Vec<Message> {
    let update = |stage: &str, more: Value| {
        let mut update = json!({"id": request["id"], "by_hub": true, "from": OLD,
                                "to": request["version"], "stage": stage, "started_at": 5});
        for (key, value) in more.as_object().unwrap() {
            update[key] = value.clone();
        }
        report(true, machine, json!({"update": update}))
    };
    let mut said = vec![
        update("waiting", json!({})),
        update("installing", json!({})),
        update("restarting", json!({})),
    ];
    match answers {
        Answers::Updates => said.push(update("restarting", json!({"outcome": "updated"}))),
        Answers::Fails => said.push(update(
            "returning",
            json!({"outcome": "failed", "failed_at": "restarting", "reason": "not_started"}),
        )),
        Answers::Refuses => {
            let refused = json!({"id": request["id"], "reason": "other_tap"});
            said = vec![report(true, machine, json!({"refused": refused}))];
        }
    }
    said
}

/// Connects a Mac that keeps answering until the hub ends the connection.
async fn mac(
    fleet: &Fleet,
    name: &'static str,
    version: &str,
    allowed: Option<bool>,
    answers: Answers,
    log: &Log,
) {
    connect(fleet, name, (version, None), allowed, answers, log).await;
}

/// Connects a worker of `machine`, which runs an old version.
async fn worker(fleet: &Fleet, name: &'static str, machine: &'static str, takes: bool, log: &Log) {
    let runs = (OLD, Some(machine));
    connect(fleet, name, runs, Some(takes), Answers::Updates, log).await;
}

async fn connect(
    fleet: &Fleet,
    name: &'static str,
    (version, machine): (&str, Option<&'static str>),
    allowed: Option<bool>,
    answers: Answers,
    log: &Log,
) {
    let token = fleet.add_mac(name);
    let stream = tokio::net::TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!("ws://{}{CONTROL_PATH}", fleet.host())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut control, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    // None is a Mac from before updates.
    let features: Vec<&str> = allowed.map(|_| FEATURE_UPDATES).into_iter().collect();
    let hello = json!({"type": "hello", "protocol": PROTOCOL_VERSION,
                       "tether_version": version, "features": features});
    control
        .send(Message::text(hello.to_string()))
        .await
        .unwrap();
    if let Some(allowed) = allowed {
        control
            .send(report(allowed, machine, json!({})))
            .await
            .unwrap();
    }
    let log = log.clone();
    tokio::spawn(async move {
        while let Some(Ok(message)) = control.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            let message: Value = serde_json::from_str(&text).unwrap();
            if message["type"] != "update" {
                continue;
            }
            let version = &message["version"];
            log.lock()
                .unwrap()
                .push(format!("{name} asked for {version}"));
            let mut words: Vec<&String> = message.as_object().unwrap().keys().collect();
            words.sort();
            assert_eq!(words, ["id", "now", "type", "version"]);
            let mut said = reports(&message, machine, answers);
            let end = said.pop().unwrap();
            for report in said {
                control.send(report).await.unwrap();
            }
            log.lock().unwrap().push(format!("{name} ended"));
            control.send(end).await.unwrap();
        }
    });
    eventually("the hub lists the Mac", async || {
        let row = status(fleet, name).await;
        row["connected"] == true && (allowed.is_none() || row["takes_updates"].is_boolean())
    })
    .await;
}

async fn status(fleet: &Fleet, name: &str) -> Value {
    let status = tether_hub::status::ask(fleet.state.path()).await.unwrap();
    let hosts = status["hosts"].as_array().unwrap();
    hosts
        .iter()
        .find(|host| host["name"] == name)
        .cloned()
        .unwrap_or_default()
}

/// Runs the program next to the hub: whether it succeeded, and what it printed.
async fn program(fleet: &Fleet, args: &[&str]) -> (bool, String, String) {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"));
    child.env_clear().args(args);
    child.arg("--state-dir").arg(&fleet.state_dir);
    let answer = tokio::task::spawn_blocking(move || child.output().unwrap())
        .await
        .unwrap();
    (
        answer.status.success(),
        String::from_utf8(answer.stdout).unwrap(),
        String::from_utf8(answer.stderr).unwrap(),
    )
}

async fn events(fleet: &Fleet) -> Vec<(String, String, String)> {
    let (_, text, _) = program(fleet, &["logs", "--json", "--lines", "512"]).await;
    let page: Value = serde_json::from_str(&text).unwrap();
    let word = |entry: &Value, key: &str| entry[key].as_str().unwrap_or_default().to_owned();
    let entries = page["entries"].as_array().unwrap().iter();
    entries
        .map(|entry| {
            (
                word(entry, "event"),
                word(entry, "label"),
                word(entry, "reason"),
            )
        })
        .filter(|(event, ..)| event.starts_with("update."))
        .collect()
}

#[tokio::test]
async fn all_macs_get_the_hubs_version_one_after_the_other() {
    let mut fleet = Fleet::start("updates-all").await;
    let log = Log::default();
    for (name, version) in [("One", OLD), ("Two", HUB), ("Three", OLD)] {
        mac(&fleet, name, version, Some(true), Answers::Updates, &log).await;
    }
    let (well, out, err) = program(&fleet, &["host", "update", "--all"]).await;
    assert!(well, "{out}{err}");
    for line in [
        format!("One: updated from {OLD} to {HUB}."),
        format!("Two: runs {HUB} already."),
        format!("Three: updated from {OLD} to {HUB}."),
    ] {
        assert!(out.contains(&line), "{out}");
    }
    // The second Mac had nothing to do, and the third was not asked before the first was done.
    let wanted = format!("asked for \"{HUB}\"");
    assert_eq!(
        *log.lock().unwrap(),
        [
            format!("One {wanted}"),
            "One ended".into(),
            format!("Three {wanted}"),
            "Three ended".into(),
        ]
    );
    let mut told = Vec::new();
    eventually("the journal has the whole story", async || {
        told = events(&fleet).await;
        told.len() >= 5
    })
    .await;
    let said = |event: &str, mac: &str, reason: &str| {
        (event.to_owned(), mac.to_owned(), reason.to_owned())
    };
    assert_eq!(
        told,
        [
            said("update.requested", "", ""),
            said("update.started", "One", "hub"),
            said("update.finished", "One", ""),
            said("update.started", "Three", "hub"),
            said("update.finished", "Three", ""),
        ]
    );
    fleet.stop().await;
}

#[tokio::test]
async fn the_first_mac_that_fails_is_the_last_one_asked() {
    let mut fleet = Fleet::start("updates-fail").await;
    let log = Log::default();
    // Nothing is sent to these three, which says nothing about the version.
    fleet.add_mac("Away");
    mac(&fleet, "Before", OLD, None, Answers::Updates, &log).await;
    mac(
        &fleet,
        "Unwilling",
        OLD,
        Some(false),
        Answers::Updates,
        &log,
    )
    .await;
    mac(&fleet, "Broken", OLD, Some(true), Answers::Fails, &log).await;
    mac(&fleet, "Last", OLD, Some(true), Answers::Updates, &log).await;
    tether_hub::admin::drain_agents(&fleet.state, "Broken", true).unwrap();

    let (well, out, err) = program(&fleet, &["host", "update", "--all", "--json"]).await;
    assert!(!well, "{out}");
    assert!(err.contains("5 of 5 Macs do not run"), "{err}");
    let view: Value = serde_json::from_str(&out).unwrap();
    let rows: Vec<(&str, &str)> = view["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["result"].as_str().unwrap(),
                row["reason"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("skipped", "host_offline"),
            ("skipped", "too_old"),
            ("skipped", "updates_off"),
            ("failed", "not_started"),
            ("not_started", ""),
        ]
    );
    let asked: Vec<String> = log.lock().unwrap().clone();
    assert!(
        asked.iter().all(|line| line.starts_with("Broken")),
        "{asked:?}"
    );

    let row = status(&fleet, "Broken").await;
    assert_eq!(row["update_failed"]["stage"], "restarting");
    assert_eq!(row["update_failed"]["reason"], "not_started");
    assert_eq!(row.get("updating"), None);
    assert_eq!(row["agent_draining"], true, "the administrator's own pause");
    let (_, text, _) = program(&fleet, &["status"]).await;
    assert!(text.contains("failed (restarting)."), "{text}");

    // What a Mac answers itself is an end too.
    mac(&fleet, "Tapped", OLD, Some(true), Answers::Refuses, &log).await;
    let (well, out, _) = program(&fleet, &["host", "update", "Tapped", "Last"]).await;
    assert!(!well);
    assert!(out.contains("Tapped: refused. "), "{out}");
    assert!(out.contains("Last: not started"), "{out}");
    fleet.stop().await;
}

#[tokio::test]
async fn a_machine_with_workers_is_one_row_after_the_macs_and_is_asked_once() {
    let mut fleet = Fleet::start("updates-workers").await;
    let log = Log::default();
    worker(&fleet, "Rack 1", "machine-1", true, &log).await;
    worker(&fleet, "Rack 2", "machine-1", true, &log).await;
    mac(&fleet, "Desk", OLD, Some(true), Answers::Updates, &log).await;
    worker(&fleet, "Closed", "machine-2", false, &log).await;
    // A worker from before machine ids says nothing about updates, as a Mac from back then.
    mac(&fleet, "Older", OLD, None, Answers::Updates, &log).await;

    let (well, out, err) = program(&fleet, &["host", "update", "--all"]).await;
    assert!(!well);
    assert!(err.contains("2 of 4 Macs do not run"), "{err}");
    for line in [
        format!("Desk: updated from {OLD} to {HUB}."),
        format!("Rack 1, Rack 2: updated from {OLD} to {HUB}."),
        "Closed: skipped. This worker is updated with its machine.".into(),
        "Older: skipped. Tether on this Mac is too old".into(),
    ] {
        assert!(out.contains(&line), "{line}: {out}");
    }
    let asked: Vec<String> = (log.lock().unwrap().iter())
        .filter(|line| line.contains("asked"))
        .map(|line| line.split(" asked").next().unwrap().to_owned())
        .collect();
    assert_eq!(asked, ["Desk", "Rack 1"], "people's devices first");

    // Both named in one command, or the other one alone: still one row, and one request.
    log.lock().unwrap().clear();
    let words = ["host", "update", "Rack 2", "Rack 1", "--json"];
    let (well, out, _) = program(&fleet, &words).await;
    assert!(well, "{out}");
    let view: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(view["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(view["hosts"][0]["name"], "Rack 2");
    let names: Vec<&str> = (view["hosts"][0]["workers"].as_array().unwrap().iter())
        .map(|worker| worker["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Rack 1", "Rack 2"]);
    assert_eq!(log.lock().unwrap().len(), 2, "one request and its end");

    assert_eq!(
        status(&fleet, "Rack 1").await["update_machine"],
        "machine-1"
    );
    let mut told = Vec::new();
    eventually("the journal has both ends", async || {
        told = events(&fleet).await;
        told.retain(|(event, label, _)| event.contains("finished") && label.starts_with("Rack"));
        told.len() >= 2
    })
    .await;
    assert_eq!(told.len(), 2, "one end for each request");
    fleet.stop().await;
}

#[tokio::test]
async fn a_version_the_hub_does_not_run_or_a_mac_it_does_not_know_starts_nothing() {
    let mut fleet = Fleet::start("updates-refused").await;
    let log = Log::default();
    mac(&fleet, "One", OLD, Some(true), Answers::Updates, &log).await;
    for (args, says) in [
        (&["One", "--version", "999.0.0"][..], "Update the hub first"),
        (&["One", "Nobody"], "has no Mac “Nobody”"),
        (&["One", "--version", "latest"], "such as 1.2.3"),
        (&["One", "--package", "other"], "Unknown option"),
        (&[], "Name the Macs"),
    ] {
        let words = [&["host", "update"][..], args].concat();
        let (well, _, err) = program(&fleet, &words).await;
        assert!(!well && err.contains(says), "{args:?}: {err}");
    }
    assert!(log.lock().unwrap().is_empty());
    // Without waiting, the hub does the work alone.
    let (well, out, err) = program(&fleet, &["host", "update", "One", "--detach"]).await;
    assert!(
        well && out.contains("The hub updates one Mac"),
        "{out}{err}"
    );
    eventually("the Mac is done", async || log.lock().unwrap().len() == 2).await;
    tokio::time::timeout(Duration::from_secs(60), fleet.stop())
        .await
        .unwrap();
}
