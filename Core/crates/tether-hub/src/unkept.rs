//! Bookings with retention `none`: what the hub refuses to store of their devices.
//!
//! [`ROUTES`] is the one list of every route that hands the hub something, each with a decision.
//! The API contract test compares it with the routes the hub answers, so a new route fails that
//! test until somebody decides here whether it may take content of such a device. The routes of a
//! test run read their decision from the list as they work: one without a line is refused.
//!
//! The hub recognizes a device by the id a request names. A request that names none is refused
//! while nobody can tell which device it is about: when the account that made the run held such a
//! device since. A client that stores a picture under another device's name is not found out.

use http::StatusCode;
use rusqlite::{Connection, params};
use serde_json::Value;
use tether_hub_link::agent::NOTHING_KEPT;
use tether_hub_link::refusal::Code;

use crate::library::{Error, Result};

/// The refusal of a request that does not say which device it is about.
pub const NAME_THE_DEVICE: &str = "The account holds or held a device booked with retention none, and this request does not say which device it is about. Name the device in deviceId. Nothing was stored.";

/// How long a device is remembered after its hold, in seconds: as long as the hub keeps a run
/// without a build.
const KEPT: i64 = 7 * 86_400;

/// What the hub does with a request that concerns a device booked with retention `none`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Refused with `nothing_kept`, before anything is stored.
    Refused,
    /// Taken. Nothing of the device stays on the hub, for the reason given.
    Taken(&'static str),
}

use Decision::{Refused, Taken};

const ACCOUNT: Decision =
    Taken("Changes accounts, tokens or settings. It takes nothing of a device.");
const LIBRARY: Decision = Taken("Belongs to the build library, which keeps the installed build.");
const PERSON: Decision =
    Taken("Only for a device session of a person, which a single-use worker never has.");
const BOOKING: Decision = Taken("Changes a booking. It takes nothing of the device.");
const OPERATOR: Decision = Taken("Acts on a Mac or a hold. It takes nothing of a device.");
const CALLER: Decision = Taken("The answer goes to the caller, and the hub keeps no copy.");
const HOLD: Decision = Taken(
    "Carries the hold to its holder. The hub keeps no copy and refuses to share it, see `share_live`.",
);
const VIEWER: Decision = Taken("Shows a live view somebody shares, which such a hold cannot.");

/// Every route that hands the hub something, and every WebSocket, as `docs/fleet-api.md` names
/// them. A line without an action stands for all actions of its route.
pub const ROUTES: &[(&str, Decision)] = &[
    // Test runs.
    (
        "POST /api/v1/runs",
        Taken(
            "Names the client, the build and the flows. A result sent with a flow is checked as one posted alone, see `runs::store_results`.",
        ),
    ),
    (
        "POST /api/v1/runs/:id/heartbeat",
        Taken("Says that the runner is alive."),
    ),
    (
        "POST /api/v1/runs/:id/cases",
        Taken(
            "Names the test cases. A result sent with one is checked as one posted alone, see `runs::store_results`.",
        ),
    ),
    ("POST /api/v1/runs/:id/device", Refused),
    ("POST /api/v1/runs/:id/flows/:idx/start", Refused),
    ("POST /api/v1/runs/:id/flows/:idx", Refused),
    ("POST /api/v1/runs/:id/flows/:idx/screenshot", Refused),
    ("POST /api/v1/runs/:id/flows/:idx/video/open", Refused),
    (
        "POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq",
        Refused,
    ),
    ("POST /api/v1/runs/:id/flows/:idx/video/end", Refused),
    // Only its `errorMessage` can hold something of a device; without one it is taken.
    ("POST /api/v1/runs/:id/finish", Refused),
    // Live views.
    ("GET /api/v1/watch", Refused),
    ("GET /api/v1/runs/:run/watch/:slot", Refused),
    ("GET /api/watch/:id", VIEWER),
    ("GET /api/watch/device/:host/:device", VIEWER),
    ("GET /api/grid/:id", VIEWER),
    // Devices and holds.
    ("POST /api/v1/sessions/:sessionId/reach", CALLER),
    ("GET /api/v1/devices/:sessionId", HOLD),
    ("GET /api/v1/devices/any", HOLD),
    ("GET /api/v1/devices/pool", HOLD),
    ("GET /api/v1/bookings/:id/attach", HOLD),
    (
        "GET /api/v1/bookings/:id/screen",
        Taken("The live screen goes to the holder. The hub keeps no copy."),
    ),
    (
        "GET /api/v1/lease/channel",
        Taken("Files, logs, ports and adb go to the holder. The hub keeps no copy."),
    ),
    ("POST /api/v1/bookings/:id", BOOKING),
    ("POST /api/v1/bookings/:id/renew", BOOKING),
    ("POST /api/v1/bookings/:id/cancel", BOOKING),
    ("POST /api/v1/bookings/:id/handover", BOOKING),
    ("POST /api/v1/bookings/:id/handover/revoke", BOOKING),
    ("POST /api/v1/bookings/:id/close-run", BOOKING),
    ("POST /api/account/bookings/:id", BOOKING),
    ("GET /api/account/bookings/:id/:tokenId/screen", Refused),
    ("POST /api/account/bookings/:id/cancel", BOOKING),
    ("POST /api/account/bookings/:id/renew", BOOKING),
    ("POST /api/account/bookings/:id/handover", BOOKING),
    ("POST /api/account/bookings/:id/handover/revoke", BOOKING),
    ("POST /api/account/bookings/:id/close-run", BOOKING),
    ("POST /api/operations/bookings/:id/handover", BOOKING),
    ("POST /api/operations/bookings/:id/handover/revoke", BOOKING),
    // The library.
    ("POST /api/v1/recordings/upload", PERSON),
    ("POST /api/v1/builds", LIBRARY),
    (
        "POST /api/v1/builders",
        Taken("Build metadata and optional compiler errors only. No device data."),
    ),
    ("PATCH /api/v1/builds/:id", LIBRARY),
    ("DELETE /api/v1/builds/:id", LIBRARY),
    ("POST /api/v1/builds/:id/schedule-deletion", LIBRARY),
    ("DELETE /api/v1/builds/:id/schedule-deletion", LIBRARY),
    (
        "POST /api/v1/comments",
        Taken("A person's or a script's own words and picture about a build. It names no device."),
    ),
    ("DELETE /api/v1/comments/:id", LIBRARY),
    ("POST /api/v1/apps", LIBRARY),
    ("PATCH /api/v1/apps/:id", LIBRARY),
    ("DELETE /api/v1/apps/:id", LIBRARY),
    ("POST /api/v1/apps/:id/merge", LIBRARY),
    ("POST /api/v1/apps/:id/split", LIBRARY),
    ("POST /api/v1/webhooks", ACCOUNT),
    ("PATCH /api/v1/webhooks/:id", ACCOUNT),
    ("DELETE /api/v1/webhooks/:id", ACCOUNT),
    ("PATCH /api/v1/settings", ACCOUNT),
    // Accounts and the hub.
    ("POST /api/account", ACCOUNT),
    ("POST /api/account/check-link", CALLER),
    ("POST /api/account/logo", ACCOUNT),
    ("POST /api/account/sign-in-proxy", ACCOUNT),
    ("POST /api/account/cli-logins", ACCOUNT),
    ("POST /api/v1/cli/logins", ACCOUNT),
    ("POST /api/v1/cli/logins/token", ACCOUNT),
    ("PUT /api/v1/profile/picture", ACCOUNT),
    ("DELETE /api/v1/profile/picture", ACCOUNT),
    ("POST /api/join", ACCOUNT),
    ("POST /api/v1/hosts/join", ACCOUNT),
    ("POST /api/leave", ACCOUNT),
    ("POST /api/v1/admin/tokens", ACCOUNT),
    ("POST /api/v1/admin/tokens/revoke", ACCOUNT),
    ("PATCH /api/v1/admin/settings", ACCOUNT),
    ("POST /api/v1/admin/hosts", ACCOUNT),
    ("POST /api/v1/admin/invites", ACCOUNT),
    ("DELETE /api/v1/admin/invites/:name", ACCOUNT),
    ("PUT /api/v1/admin/alerts/:name", ACCOUNT),
    ("DELETE /api/v1/admin/alerts/:name", ACCOUNT),
    ("POST /api/v1/admin/alerts/:name/test", ACCOUNT),
    ("PUT /api/v1/admin/launch-defaults/:app", ACCOUNT),
    ("DELETE /api/v1/admin/launch-defaults/:app", ACCOUNT),
    ("PUT /api/v1/admin/device-pools", ACCOUNT),
    ("POST /api/v1/admin/sign-in-links", ACCOUNT),
    ("DELETE /api/v1/admin/sign-in-links", ACCOUNT),
    ("POST /api/v1/admin/hosts/update", OPERATOR),
    ("PUT /api/v1/admin/devices/:device/tags", OPERATOR),
    ("POST /api/v1/admin/holds/release", OPERATOR),
    ("POST /api/v1/admin/hosts/:host/drain", OPERATOR),
    ("POST /api/v1/admin/hosts/:host/resume", OPERATOR),
    ("POST /api/v1/admin/hosts/:host/baselines/remove", OPERATOR),
    ("POST /api/hosts/:host/drain", OPERATOR),
    ("POST /api/hosts/:host/resume", OPERATOR),
    ("POST /api/hosts/:host/remove", OPERATOR),
    ("POST /api/components", OPERATOR),
];

/// The decision for a request `method` of `path`, whose segments are matched with the list's:
/// one that starts with `:` stands for any. A request without a line is refused.
fn decision(method: &str, path: &[&str]) -> Decision {
    let matches = |route: &str| {
        let Some((verb, pattern)) = route.split_once(" /") else {
            return false;
        };
        let pattern: Vec<&str> = pattern.split('/').collect();
        verb == method
            && pattern.len() == path.len()
            && (pattern.iter().zip(path)).all(|(want, is)| want.starts_with(':') || want == is)
    };
    ROUTES
        .iter()
        .find(|(route, _)| matches(route))
        .map_or(Refused, |(_, decision)| *decision)
}

/// The code of a refusal made here, for the answers of the library and of live views.
pub(crate) fn code_of(message: &str) -> Option<Code> {
    matches!(message, NOTHING_KEPT | NAME_THE_DEVICE).then_some(Code::NothingKept)
}

fn refused(sentence: &str) -> Error {
    Error(StatusCode::CONFLICT, sentence.into())
}

/// Writes down that hold `hold` of `owner` has the device `session`, before the device is opened.
pub(crate) fn began(
    database: &Connection,
    hold: &str,
    session: &str,
    owner: &str,
    now: i64,
) -> rusqlite::Result<()> {
    database.execute(
        "INSERT INTO unkept_devices(hold,session,owner,since) VALUES(?1,?2,?3,?4)
         ON CONFLICT(hold) DO NOTHING",
        params![hold, session, owner, now],
    )?;
    Ok(())
}

/// Hold `hold` is over. With `used` its device stays refused; a hold the Mac never granted forgets
/// the device, because it may still go to somebody else. Its line stays without one, so that a
/// [`began`] still on its way to the database cannot open it again.
pub(crate) fn ended(
    database: &Connection,
    hold: &str,
    used: bool,
    now: i64,
) -> rusqlite::Result<()> {
    let change = if used {
        "UPDATE unkept_devices SET ended=?2 WHERE hold=?1"
    } else {
        "INSERT INTO unkept_devices(hold,session,owner,since,ended) VALUES(?1,'','',?2,?2)
         ON CONFLICT(hold) DO UPDATE SET session='', owner='', ended=?2"
    };
    database.execute(change, params![hold, now])?;
    Ok(())
}

/// No hold outlives the hub's process: those it finds open ended with the last one.
pub(crate) fn settle(database: &Connection, now: i64) -> rusqlite::Result<()> {
    database.execute(
        "UPDATE unkept_devices SET ended=?1 WHERE ended IS NULL",
        [now],
    )?;
    Ok(())
}

pub(crate) fn prune(database: &Connection, now: i64) -> rusqlite::Result<()> {
    database.execute("DELETE FROM unkept_devices WHERE ended<?1", [now - KEPT])?;
    Ok(())
}

fn is_unkept(database: &Connection, session: &str) -> rusqlite::Result<bool> {
    database.query_row(
        "SELECT EXISTS(SELECT 1 FROM unkept_devices WHERE session=?1)",
        [session],
        |row| row.get(0),
    )
}

/// The device a case or a run was reported with, of the latest that named one.
fn reported(database: &Connection, run: &str, index: Option<i64>) -> rusqlite::Result<Vec<String>> {
    let mut query = database.prepare_cached(
        "SELECT DISTINCT json_extract(device,'$.deviceId') FROM flow_cases
             WHERE run_id=?1 AND (?2 IS NULL OR idx=?2) AND json_extract(device,'$.deviceId') IS NOT NULL
         UNION SELECT DISTINCT json_extract(device,'$.deviceId') FROM flow_devices
             WHERE run_id=?1 AND ?2 IS NULL AND json_extract(device,'$.deviceId') IS NOT NULL",
    )?;
    query
        .query_map(params![run, index], |row| row.get(0))?
        .collect()
}

/// Whether the hub may take the request `path` (the segments after `runs/<run>/`) of run `run`.
///
/// The device is the one the request names, else its flow's, else any of the run's. When nobody
/// named one, the request is refused if the account behind the run held a device booked with
/// retention `none` at any time since the run was made.
pub(crate) fn check_run(
    database: &Connection,
    run: &str,
    path: &[&str],
    fields: &Value,
) -> Result<()> {
    let mut route = vec!["api", "v1", "runs", run];
    route.extend_from_slice(path);
    let method = match path.first() {
        Some(&"watch") => "GET",
        _ => "POST",
    };
    if decision(method, &route) != Refused
        || (path == ["finish"] && fields["errorMessage"].as_str().is_none_or(str::is_empty))
    {
        return Ok(());
    }
    let index = match path {
        ["flows", index, ..] => index.parse::<i64>().ok(),
        _ => None,
    };
    let mut devices: Vec<String> = fields["deviceId"]
        .as_str()
        .map(str::trim)
        .filter(|device| !device.is_empty())
        .map(|device| vec![device.to_owned()])
        .unwrap_or_default();
    // A result cannot be moved to another device: what the flow started on counts as well.
    if index.is_some() || devices.is_empty() {
        devices.extend(reported(database, run, index)?);
    }
    if devices.is_empty() && index.is_some() {
        devices = reported(database, run, None)?;
    }
    for device in &devices {
        if is_unkept(database, device)? {
            return Err(refused(NOTHING_KEPT));
        }
    }
    if !devices.is_empty() {
        return Ok(());
    }
    // A run's owner is the account, or one of its tokens as `token:<account>:<id>`.
    let doubtful: bool = database.query_row(
        "SELECT EXISTS(SELECT 1 FROM unkept_devices AS u, flow_runs AS r WHERE r.id=?1
             AND (r.owner=u.owner OR substr(r.owner,1,length(u.owner)+7)='token:'||u.owner||':')
             AND (u.ended IS NULL OR u.ended>=r.created_at))",
        [run],
        |row| row.get(0),
    )?;
    if doubtful {
        return Err(refused(NAME_THE_DEVICE));
    }
    Ok(())
}

/// Whether `owner` may publish a live view that belongs to no run, and so names no device.
pub(crate) fn check_watch(database: &Connection, owner: &str) -> Result<()> {
    if decision("GET", &["api", "v1", "watch"]) != Refused {
        return Ok(());
    }
    let holds: bool = database.query_row(
        "SELECT EXISTS(SELECT 1 FROM unkept_devices WHERE owner=?1 AND ended IS NULL)",
        [owner],
        |row| row.get(0),
    )?;
    if holds {
        return Err(refused(NAME_THE_DEVICE));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Role;
    use crate::history::History;
    use crate::library::Actor;
    use crate::runs;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn actor(id: &str) -> Actor {
        Actor {
            id: id.into(),
            token_id: Some("reporter".into()),
            name: "QA".into(),
            role: Role::Qa,
        }
    }

    fn run(database: &Connection, owner: &str, at: i64) -> String {
        let body = json!({"client": "test", "flows": [{"name": "Login"}, {"name": "Pay"}]});
        let made = runs::create(database, &actor(owner), &body, at).unwrap();
        made["id"].as_str().unwrap().to_owned()
    }

    fn sentence(result: Result<()>) -> Option<String> {
        result.err().map(|Error(status, message)| {
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(code_of(&message), Some(Code::NothingKept));
            message
        })
    }

    #[test]
    fn a_route_without_a_line_is_refused_and_parameters_match_anything() {
        let path = |text: &'static str| text.split('/').collect::<Vec<_>>();
        assert_eq!(
            decision("POST", &path("api/v1/runs/a/flows/3/screenshot")),
            Refused
        );
        assert!(matches!(
            decision("POST", &path("api/v1/runs/a/heartbeat")),
            Taken(_)
        ));
        assert_eq!(decision("POST", &path("api/v1/runs/a/notes")), Refused);
        assert_eq!(decision("PUT", &path("api/v1/runs/a/heartbeat")), Refused);
    }

    #[test]
    fn every_storing_request_of_a_run_on_such_a_device_is_refused_and_others_are_not() {
        let scratch = tempfile::tempdir().unwrap();
        let history = History::open(scratch.path(), NOW).unwrap();
        let database = history.database();
        began(&database, "h1", "device-a", "qa", NOW).unwrap();
        let named = json!({"deviceId": "device-a", "sessionId": "s", "errorMessage": "No."});
        let other = json!({"deviceId": "device-b", "sessionId": "s", "errorMessage": "No."});
        let id = run(&database, "qa", NOW);
        for path in [
            &["device"][..],
            &["flows", "0", "start"],
            &["flows", "0"],
            &["flows", "0", "screenshot"],
            &["flows", "0", "video", "open"],
            &["flows", "0", "video", "chunks", "1"],
            &["flows", "0", "video", "end"],
            &["finish"],
            &["watch", "0"],
        ] {
            let said = |fields: &Value| sentence(check_run(&database, &id, path, fields));
            assert_eq!(said(&named).as_deref(), Some(NOTHING_KEPT), "{path:?}");
            assert_eq!(said(&other), None, "{path:?}");
            if path != ["finish"] {
                assert_eq!(
                    said(&json!({})).as_deref(),
                    Some(NAME_THE_DEVICE),
                    "{path:?}"
                );
            }
        }
        for path in [&["heartbeat"][..], &["cases"], &["finish"]] {
            assert_eq!(sentence(check_run(&database, &id, path, &json!({}))), None);
        }
    }

    #[test]
    fn a_flow_keeps_the_device_it_started_on() {
        let scratch = tempfile::tempdir().unwrap();
        let history = History::open(scratch.path(), NOW).unwrap();
        let database = history.database();
        let id = run(&database, "qa", NOW);
        let start = |flow: &str, device: &str| {
            let fields = json!({"sessionId": "s", "deviceId": device});
            runs::update(
                &database,
                &actor("qa"),
                &id,
                &["flows", flow, "start"],
                &fields,
                NOW,
            )
        };
        start("0", "device-a").unwrap();
        start("1", "device-b").unwrap();
        began(&database, "h1", "device-a", "qa", NOW).unwrap();
        let check =
            |path: &[&str], fields: Value| sentence(check_run(&database, &id, path, &fields));
        assert_eq!(
            check(&["flows", "0", "screenshot"], Value::Null).as_deref(),
            Some(NOTHING_KEPT)
        );
        assert_eq!(check(&["flows", "1", "screenshot"], Value::Null), None);
        // A request cannot rename the device its flow ran on.
        assert_eq!(
            check(&["flows", "0"], json!({"deviceId": "device-b"})).as_deref(),
            Some(NOTHING_KEPT)
        );
    }

    #[test]
    fn a_run_that_names_no_device_is_refused_only_for_the_account_and_only_since_the_hold() {
        let scratch = tempfile::tempdir().unwrap();
        let history = History::open(scratch.path(), NOW).unwrap();
        let database = history.database();
        let (mine, theirs) = (run(&database, "qa", NOW), run(&database, "dev", NOW));
        let said = |run: &str| {
            sentence(check_run(
                &database,
                run,
                &["flows", "0", "screenshot"],
                &Value::Null,
            ))
        };
        assert_eq!(said(&mine), None);
        assert_eq!(sentence(check_watch(&database, "qa")), None);
        began(&database, "h1", "device-a", "qa", NOW + 1).unwrap();
        assert_eq!(said(&mine).as_deref(), Some(NAME_THE_DEVICE));
        assert_eq!(said(&theirs), None);
        assert_eq!(
            sentence(check_watch(&database, "qa")).as_deref(),
            Some(NAME_THE_DEVICE)
        );
        assert_eq!(sentence(check_watch(&database, "dev")), None);
        ended(&database, "h1", true, NOW + 10).unwrap();
        assert_eq!(said(&mine).as_deref(), Some(NAME_THE_DEVICE));
        assert_eq!(sentence(check_watch(&database, "qa")), None);
        // One made after the hold cannot be about it unless it names it.
        assert_eq!(said(&run(&database, "qa", NOW + 11)), None);
    }

    #[test]
    fn a_hold_the_mac_never_granted_leaves_nothing_and_a_restart_ends_the_open_ones() {
        let scratch = tempfile::tempdir().unwrap();
        let history = History::open(scratch.path(), NOW).unwrap();
        let database = history.database();
        began(&database, "h1", "device-a", "qa", NOW).unwrap();
        ended(&database, "h1", false, NOW).unwrap();
        assert!(!is_unkept(&database, "device-a").unwrap());
        // Written down late, after the end: still nothing.
        ended(&database, "h0", false, NOW).unwrap();
        began(&database, "h0", "device-a", "qa", NOW).unwrap();
        assert!(!is_unkept(&database, "device-a").unwrap());
        assert_eq!(sentence(check_watch(&database, "qa")), None);
        began(&database, "h2", "device-b", "qa", NOW).unwrap();
        settle(&database, NOW + 5).unwrap();
        assert!(is_unkept(&database, "device-b").unwrap());
        assert_eq!(sentence(check_watch(&database, "qa")), None);
        prune(&database, NOW + 5 + KEPT).unwrap();
        assert!(is_unkept(&database, "device-b").unwrap());
        prune(&database, NOW + 6 + KEPT).unwrap();
        assert!(!is_unkept(&database, "device-b").unwrap());
    }
}
