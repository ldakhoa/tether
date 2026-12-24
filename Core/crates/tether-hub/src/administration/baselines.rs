//! The versions that disposable devices start from, for an administrator without the fleet page:
//! list them with the Macs that have them, and have the pool of one Mac remove one.
//!
//! A pool of disposable workers is several Macs to the hub, one for each slot. The list of the
//! pool comes from one of them, and each names the version of its own device, so every Mac a row
//! names reaches the right pool.

use std::collections::BTreeMap;
use std::io;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::administration::REMOVABLE;
use tether_hub_link::baseline;
use tether_hub_link::baseline::removal::Answer as Removal;
use tether_hub_link::baseline::report::Summary;

use super::hosts::{UNKNOWN, find};
use super::{Answer, By, ok, only_fields, refusal, text_field, unreadable};
use crate::fleet::Shared;
use crate::fleet::removals::Pool;
use crate::status::write_rows;

/// The most rows of one answer, and the most Macs of a row.
const MOST: usize = 1024;
const MACS: usize = 64;

/// One row for each version with the same content, with the Macs that have it.
fn rows(pools: &[Pool]) -> Vec<Value> {
    type Key = (String, u32, String, Option<String>);
    let mut found: BTreeMap<Key, (&Summary, Vec<Value>, u32)> = BTreeMap::new();
    for pool in pools {
        let device = pool.report.device.as_ref();
        for one in (pool.report.pool.iter().flatten()).chain(device) {
            let key = (
                one.name.clone(),
                one.version,
                one.digest.clone(),
                one.stale.clone(),
            );
            let (_, macs, workers) = found.entry(key).or_insert((one, Vec::new(), 0));
            if macs.last().is_none_or(|mac| mac["host"] != pool.id) && macs.len() < MACS {
                macs.push(json!({
                    "host": pool.id, "host_name": pool.name, "removes": pool.report.removes,
                }));
            }
            *workers += u32::from(device.is_some_and(|device| std::ptr::eq(device, one)));
        }
    }
    found
        .into_values()
        .take(MOST)
        .map(|(one, macs, workers)| {
            let mut row = json!(one);
            row["workers"] = workers.into();
            row["hosts"] = macs.into();
            row
        })
        .collect()
}

pub(super) fn list(shared: &Shared) -> Value {
    shared.refresh();
    json!({"items": rows(&shared.pool_reports())})
}

pub(super) fn write_list(list: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    use std::io::Write;
    let items = list["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if items.is_empty() {
        return writeln!(out, "No connected Mac has a pool with baselines.");
    }
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let heads = ["BASELINE", "KIND", "PLATFORM", "WORKERS", "STALE", "MACS"];
    let mut rows = vec![heads.map(str::to_owned)];
    for item in items {
        let macs: Vec<_> = (item["hosts"].as_array().into_iter().flatten())
            .map(|mac| text(&mac["host_name"]))
            .collect();
        rows.push([
            format!("{}@{}", text(&item["name"]), item["version"]),
            text(&item["kind"]),
            text(&item["platform"]),
            item["workers"].to_string(),
            text(&item["stale"]),
            macs.join(", "),
        ]);
    }
    write_rows(&rows, "", out)
}

/// What `result` means, for whoever reads it.
fn sentence(result: &str, id: &str, mac: &str) -> String {
    match result {
        REMOVABLE => format!(
            "The pool of {mac} takes this request. Add --apply to have it remove {id} unless \
             something uses it."
        ),
        "removed" => format!("Removed {id} from the pool of {mac}."),
        "in_use" => format!(
            "The pool of {mac} still uses {id}: a device, a preparation or a workers file. \
             Nothing was removed."
        ),
        "not_allowed" => format!(
            "The workers file of {mac} does not allow this. Its owner adds \"remote_remove\": true, \
             or removes the version there with tether-fleet baseline remove."
        ),
        "no_such_version" => format!("The pool of {mac} has no {id}."),
        "pending" => format!(
            "The supervisor of {mac} has not answered. It may still remove {id} within ten \
             minutes; look at baselines again before you repeat this."
        ),
        _ => format!("{mac} could not remove {id}. Look at tether-fleet doctor workers there."),
    }
}

/// Has the pool of Mac `wanted` remove the version the body names, or with no `apply` says
/// whether it would be asked.
pub(super) async fn remove(
    shared: &Shared,
    by: &By,
    wanted: &str,
    body: &Value,
    text: bool,
) -> Answer {
    if let Err(refused) = only_fields(body, &["baseline", "apply"]) {
        return refused;
    }
    let id = match text_field(body, "baseline") {
        Ok(Some(id)) if baseline::version(id).is_ok() => id,
        Ok(_) => return unreadable(),
        Err(refused) => return refused,
    };
    let apply = match &body["apply"] {
        Value::Null => false,
        Value::Bool(apply) => *apply,
        _ => return unreadable(),
    };
    let Some(host) = find(shared, wanted) else {
        return refusal(StatusCode::NOT_FOUND, UNKNOWN);
    };
    let pools = shared.pool_reports();
    let Some(pool) = pools.iter().find(|pool| pool.id == host.id) else {
        return refusal(
            StatusCode::CONFLICT,
            "This Mac is not connected, or it is no worker of a pool with baselines.",
        );
    };
    let result = if !pool.report.removes {
        Removal::NotAllowed.word()
    } else if !apply {
        REMOVABLE
    } else {
        match shared.remove_baseline(&host.id, id, by.actor()).await {
            Ok(answer) => answer.word(),
            Err(sentence) => return refusal(StatusCode::SERVICE_UNAVAILABLE, &sentence),
        }
    };
    let said = json!({"host": host.id, "host_name": host.name, "baseline": id, "result": result});
    ok(said, text, |_, out| {
        use std::io::Write;
        writeln!(out, "{}", sentence(result, id, &host.name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_hub_link::baseline::report::Report;

    fn version(name: &str, number: u32, digest: char) -> Summary {
        Summary {
            name: name.into(),
            version: number,
            kind: "image".into(),
            platform: "ios".into(),
            digest: digest.to_string().repeat(64),
            stale: None,
        }
    }

    fn pool(name: &str, device: Option<Summary>, pool: Option<Vec<Summary>>) -> Pool {
        Pool {
            id: name.to_lowercase().replace(' ', "-"),
            name: name.into(),
            report: Report {
                device,
                pool,
                removes: true,
                learns: None,
            },
        }
    }

    #[test]
    fn a_version_names_each_mac_once_and_other_content_is_another_row() {
        let shop = version("shop", 1, 'a');
        let pools = [
            pool(
                "Studio 1",
                Some(shop.clone()),
                Some(vec![shop.clone(), version("shop", 2, 'b')]),
            ),
            pool("Studio 2", Some(shop), None),
            pool("Attic 1", Some(version("shop", 1, 'c')), None),
        ];
        let rows = rows(&pools);
        let brief: Vec<_> = rows
            .iter()
            .map(|row| {
                let macs = row["hosts"].as_array().unwrap();
                let macs: Vec<_> = macs
                    .iter()
                    .map(|mac| mac["host"].as_str().unwrap())
                    .collect();
                (
                    row["version"].as_u64().unwrap(),
                    macs,
                    row["workers"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            brief,
            [
                (1, vec!["studio-1", "studio-2"], 2),
                (1, vec!["attic-1"], 1),
                (2, vec!["studio-1"], 0),
            ]
        );
        let mut out = Vec::new();
        write_list(&json!({"items": rows}), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("shop@1") && text.contains("Studio 1, Studio 2"));
    }

    #[test]
    fn every_result_has_a_sentence_of_its_own() {
        let results = [
            REMOVABLE,
            Removal::Removed.word(),
            Removal::InUse.word(),
            Removal::NotAllowed.word(),
            Removal::NoSuchVersion.word(),
            Removal::Pending.word(),
            Removal::Failed.word(),
        ];
        let said: std::collections::HashSet<_> = results
            .iter()
            .map(|result| sentence(result, "shop@1", "Studio Mac"))
            .collect();
        assert_eq!(said.len(), results.len());
    }
}
