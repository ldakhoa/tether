//! The Macs and their pools, for an administrator without the fleet page: list them, and pause or
//! go on with the agents of one. A Mac has exactly one pool, so pausing a pool is pausing its Mac.

use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};

use super::{Answer, By, not_saved, ok, refusal};
use crate::admin::{self, AdminError};
use crate::fleet::Shared;
use crate::status::{ago, write_kept, write_rows};
use crate::store::HostRecord;

pub(super) const UNKNOWN: &str = "The fleet has no such Mac.";

/// The Mac `wanted` names: by its id, else by its name.
pub(super) fn find(shared: &Shared, wanted: &str) -> Option<HostRecord> {
    let fleet = shared.fleet();
    let wanted = wanted.trim();
    let named = |host: &&HostRecord| host.name == wanted;
    (fleet.hosts.iter().find(|host| host.id == wanted))
        .or_else(|| fleet.hosts.iter().find(named))
        .cloned()
}

/// What a listing shows of each Mac, and nothing of its devices.
const FIELDS: &[&str] = &[
    "id",
    "name",
    "connected",
    "agent_draining",
    "agent_slots",
    "tether_version",
    "last_seen",
    "level",
    "free",
    "total",
    "takes_updates",
    "newest_version",
    "updating",
    "update_failed",
    "update_machine",
    "retires_at",
    "kept_because",
];

pub(super) fn list(shared: &Shared) -> Value {
    let hosts: Vec<Value> = (shared.operator_listing().iter())
        .map(|row| {
            (FIELDS.iter())
                .map(|name| ((*name).to_owned(), row[*name].clone()))
                .collect::<serde_json::Map<_, _>>()
                .into()
        })
        .collect();
    json!({"hosts": hosts})
}

pub(super) fn write_hosts(list: &Value, now: i64, out: &mut impl Write) -> io::Result<()> {
    let hosts = list["hosts"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if hosts.is_empty() {
        return writeln!(out, "No Macs.");
    }
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let mut rows = vec![
        [
            "MAC",
            "NAME",
            "CONNECTED",
            "AGENTS",
            "LOAD",
            "FREE",
            "TETHER",
            "LAST SEEN",
        ]
        .map(str::to_owned),
    ];
    for host in hosts {
        let connected = host["connected"] == true;
        rows.push([
            text(&host["id"]),
            text(&host["name"]),
            if connected { "yes" } else { "no" }.to_owned(),
            if host["agent_draining"] == true {
                "paused"
            } else {
                "allowed"
            }
            .to_owned(),
            if connected {
                text(&host["level"])
            } else {
                "-".to_owned()
            },
            match (host["free"].as_u64(), host["total"].as_u64()) {
                (Some(free), Some(total)) if connected => format!("{free}/{total}"),
                _ => "-".to_owned(),
            },
            text(&host["tether_version"]),
            if connected {
                "now".to_owned()
            } else {
                ago(host["last_seen"].as_i64(), now)
            },
        ]);
    }
    write_rows(&rows, "", out)?;
    write_kept(hosts, now, out)
}

pub(super) fn pools(shared: &Shared) -> Value {
    shared.refresh();
    json!({"pools": shared.pool_rows()})
}

pub(super) fn write_pools(list: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let pools = list["pools"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if pools.is_empty() {
        return writeln!(out, "No Macs.");
    }
    super::status::write_pool_rows(pools, out)
}

/// What `tether hub host drain-agents` and `resume-agents` print.
pub(crate) fn write_drain(id: &str, draining: bool, out: &mut impl Write) -> io::Result<()> {
    let action = if draining { "draining" } else { "enabled" };
    writeln!(out, "{id}\tagents {action}")
}

/// Pauses Mac `wanted` for agents, or goes on. What agents hold there goes on to its end.
pub(super) async fn drain(
    shared: &Arc<Shared>,
    by: &By,
    wanted: &str,
    drain: bool,
    text: bool,
) -> Answer {
    let Some(host) = find(shared, wanted) else {
        return refusal(StatusCode::NOT_FOUND, UNKNOWN);
    };
    let (writer, by) = (shared.clone(), by.clone());
    let done = tokio::task::spawn_blocking(move || {
        // Waiting for the file can take a moment, and the administrator may be one no longer.
        if !by.allowed(&writer) {
            return None;
        }
        let done = admin::drain_agents(&writer.state, &host.id, drain);
        // Applies it now rather than at the next request.
        writer.refresh();
        Some(done)
    })
    .await;
    match done {
        Ok(Some(Ok(record))) => ok(
            json!({"host": record.id, "host_name": record.name, "draining": record.drain_agents}),
            text,
            |answer, out| {
                let id = answer["host"].as_str().unwrap_or_default();
                write_drain(id, answer["draining"] == true, out)
            },
        ),
        Ok(None) => refusal(StatusCode::FORBIDDEN, super::REFUSED),
        Ok(Some(Err(AdminError::Missing { .. }))) => refusal(StatusCode::NOT_FOUND, UNKNOWN),
        Ok(Some(Err(error))) => not_saved(&error),
        Err(error) => not_saved(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_macs_in_one_table() {
        let list = json!({"hosts": [
            {"id": "studio-mac", "name": "Studio Mac", "connected": true, "agent_draining": true,
             "level": "calm", "free": 1, "total": 2, "tether_version": "1.2.3", "last_seen": 1000},
            {"id": "attic-mac", "name": "Attic Mac", "connected": false, "agent_draining": false,
             "level": "unknown", "free": 0, "total": 0, "tether_version": null, "last_seen": null},
            {"id": "shelf-mac", "name": "Shelf Mac", "connected": false, "agent_draining": true,
             "level": "unknown", "last_seen": 1000 - 40 * 86_400, "kept_because": "paused"},
            {"id": "new-mac", "name": "New Mac", "connected": false, "agent_draining": false,
             "level": "unknown", "last_seen": null, "kept_because": "in_use"},
        ]});
        let mut out = Vec::new();
        write_hosts(&list, 1000, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let line = |name: &str| text.lines().find(|line| line.starts_with(name)).unwrap();
        for part in ["yes", "paused", "calm", "1/2", "1.2.3", "now"] {
            assert!(line("studio-mac").contains(part), "{part}: {text}");
        }
        for part in ["no", "allowed", "never"] {
            assert!(line("attic-mac").contains(part), "{part}: {text}");
        }
        assert!(!line("attic-mac").contains("0/0"));
        let kept = text.lines().rev().take(2).collect::<Vec<_>>();
        assert!(kept[1].starts_with("shelf-mac was last seen "), "{text}");
        assert!(kept[1].contains("stays on the list: it is paused for agents."));
        assert!(kept[0].starts_with("new-mac never connected and stays"));
    }

    #[test]
    fn says_whether_agents_are_paused_as_the_host_command_does() {
        let mut out = Vec::new();
        write_drain("studio-mac", true, &mut out).unwrap();
        write_drain("studio-mac", false, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "studio-mac\tagents draining\nstudio-mac\tagents enabled\n"
        );
    }
}
