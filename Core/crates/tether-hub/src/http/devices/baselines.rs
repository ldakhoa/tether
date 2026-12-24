//! `GET /api/v1/baselines`: what the disposable workers a device token may use are made from.
//!
//! A booking chooses a worker by its baseline; [`super::keep_newest`] says which version a request
//! means.

use std::collections::BTreeMap;

use tether_hub_link::baseline::report::{Report, Summary};

use crate::fleet::viewer::Viewer;

use super::{Body, Response, Shared, StatusCode, Value, error, json, json_response};

/// The most rows of one answer.
const MOST: usize = 1024;

/// What makes two reports the same row: name, version, content and why it is out of date.
type Key = (String, u32, String, Option<String>);

/// One row for each version with the same content, with how many connected workers run it.
fn rows(reports: impl IntoIterator<Item = Report>) -> Vec<Value> {
    let mut found: BTreeMap<Key, (Summary, u32)> = BTreeMap::new();
    let mut add = |one: Summary, workers: u32| {
        let key = (
            one.name.clone(),
            one.version,
            one.digest.clone(),
            one.stale.clone(),
        );
        found.entry(key).or_insert((one, 0)).1 += workers;
    };
    for report in reports {
        for one in report.pool.into_iter().flatten() {
            add(one, 0);
        }
        if let Some(one) = report.device {
            add(one, 1);
        }
    }
    found
        .into_values()
        .take(MOST)
        .map(|(one, workers)| {
            let mut row = json!(one);
            row["workers"] = workers.into();
            row
        })
        .collect()
}

pub(super) fn list<'a>(shared: &Shared, viewer: impl Into<Viewer<'a>>) -> Response<Body> {
    let viewer = viewer.into();
    let mut hosts = shared.agent_listing(viewer);
    let fleet = shared.fleet();
    if viewer
        .account(&fleet.team)
        .and_then(|key| fleet.team.dashboard(key, &mut hosts))
        .is_none()
    {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        );
    }
    // A Mac the token's device pool does not name has no `device_agent` here.
    let reports = hosts
        .iter()
        .filter(|host| host["device_agent"] == true)
        .filter_map(|host| serde_json::from_value::<Report>(host["baselines"].clone()).ok());
    json_response(shared, StatusCode::OK, json!({"items": rows(reports)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, digest: char, stale: Option<&str>) -> Summary {
        Summary {
            name: name.into(),
            version: 1,
            kind: "image".into(),
            platform: "ios".into(),
            digest: digest.to_string().repeat(64),
            stale: stale.map(str::to_owned),
        }
    }

    #[test]
    fn workers_of_one_version_are_one_row_and_different_content_is_told_apart() {
        let list = vec![one("shop", 'a', None), one("phone", 'b', None)];
        let report = |device: Summary, pool| Report {
            device: Some(device),
            pool,
            removes: false,
            learns: None,
        };
        let rows = rows([
            report(one("shop", 'a', None), Some(list)),
            report(one("shop", 'a', None), None),
            // Another Mac saved something else under the same name.
            report(one("shop", 'c', Some("runtime_changed")), None),
        ]);
        let brief: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap(),
                    row["workers"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(brief, [("phone", 0), ("shop", 2), ("shop", 1)]);
        assert_eq!(rows[2]["stale"], "runtime_changed");
        assert!(rows[1].get("stale").is_none());
    }
}
