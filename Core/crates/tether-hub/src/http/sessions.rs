//! `GET /api/account/sessions`: the device sessions of the signed-in member, or of everyone for an
//! administrator. Those under way come from memory, those that ended from the table they are
//! recorded in when they end.

use std::collections::HashMap;

use serde_json::Value;

use super::*;
use crate::operations::bookings::Kind;
use crate::operations::usage::{self, Finished};
use crate::sessions::Live;

const SIGN_IN: &str = "Sign in to see device sessions.";
/// How many sessions a page has unless it asks, and at most.
const PAGE: usize = 50;
const LONGEST_PAGE: usize = 100;

/// The names the answer shows for ids: the fleet's Macs and its members.
struct Names {
    hosts: HashMap<String, String>,
    people: HashMap<String, String>,
    /// Only an administrator is told whose session each is.
    owners: bool,
}

impl Names {
    fn owner(&self, item: &mut Value, member: Option<&str>) {
        if !self.owners {
            return;
        }
        // Null once the member has left the team.
        item["owner"] = json!(member.and_then(|id| self.people.get(id)));
    }
}

fn live_item(id: &str, live: &Live, names: &Names) -> Value {
    let facts = &live.facts;
    let mut item = json!({
        "id": id, "state": "live",
        "kind": if facts.kind == Kind::Person { "person" } else { "agent" },
        "host_id": facts.host,
        "host": names.hosts.get(&facts.host).or(facts.label.as_ref()),
        "device_id": facts.device, "device": facts.name, "model": facts.model,
        "platform": facts.platform, "started": live.started, "run_id": facts.run,
    });
    if let Some(label) = &facts.purpose {
        item["label"] = json!(label);
    }
    if let Some(agent) = &facts.agent {
        item["agentLabel"] = json!(agent);
    }
    if let Some(left) = live.left {
        item["ends_in_seconds"] = json!(left);
    }
    names.owner(&mut item, facts.member.as_deref());
    item
}

fn ended_item(row: &Finished, names: &Names) -> Value {
    let mut item = json!({
        "id": row.id.to_string(), "state": "ended",
        "kind": if row.person { "person" } else { "agent" },
        "host_id": row.host,
        "host": names.hosts.get(&row.host).or(row.host_label.as_ref()),
        "device_id": row.device, "device": row.device_label, "model": row.model,
        "platform": row.platform, "started": row.started, "run_id": row.run,
        "ended": row.ended, "reason": row.reason,
    });
    names.owner(&mut item, row.member.as_deref());
    item
}

/// What a page of sessions under way goes on after: when the last one began, and its id.
fn live_cursor(text: &str) -> Option<(i64, String)> {
    let (started, id) = text.split_once('.')?;
    let known = id.len() == 22
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    known.then_some((started.parse().ok()?, id.to_owned()))
}

pub(super) async fn list(shared: Arc<Shared>, request: &Request<Incoming>) -> Response<Body> {
    let Some(actor) =
        member(&shared, request.headers()).and_then(|user| shared.fleet().team.actor(&user.key))
    else {
        return error(&shared, StatusCode::UNAUTHORIZED, SIGN_IN);
    };
    let wrong = |what: &str| error(&shared, StatusCode::BAD_REQUEST, what);
    let Some(pairs) = operations::query(request, &["state", "cursor", "limit"]) else {
        return wrong("Check the query.");
    };
    let get = |name: &str| pairs.get(name).map(String::as_str);
    let limit = match get("limit").map(str::parse::<usize>) {
        None => PAGE,
        Some(Ok(limit)) if (1..=LONGEST_PAGE).contains(&limit) => limit,
        Some(_) => return wrong("limit is a number from 1 to 100."),
    };
    let fleet = shared.fleet();
    let names = Names {
        hosts: fleet
            .hosts
            .iter()
            .map(|host| (host.id.clone(), host.name.clone()))
            .collect(),
        people: people(&fleet),
        owners: actor.role == accounts::Role::Admin,
    };
    let own = (!names.owners).then(|| actor.id.clone());
    let (items, next) = match get("state") {
        None | Some("live") => {
            let after = match get("cursor").map(live_cursor) {
                None => None,
                Some(Some(after)) => Some(after),
                Some(None) => return wrong("This cursor is not from this list."),
            };
            let rows = under_way(&shared, &fleet, own.as_deref());
            let mut rows: Vec<_> = rows
                .into_iter()
                // Newest first, and by id among those that began together.
                .filter(|(id, live)| {
                    after.as_ref().is_none_or(|(started, last)| {
                        live.started < *started || (live.started == *started && id > last)
                    })
                })
                .collect();
            let more = rows.len() > limit;
            rows.truncate(limit);
            let next = rows
                .last()
                .filter(|_| more)
                .map(|(id, live)| format!("{}.{id}", live.started));
            let items: Vec<_> = rows
                .iter()
                .map(|(id, live)| live_item(id, live, &names))
                .collect();
            (items, next)
        }
        Some("ended") => {
            let before = match get("cursor").map(str::parse::<i64>) {
                None => i64::MAX,
                Some(Ok(before)) if before > 0 => before,
                Some(_) => return wrong("This cursor is not from this list."),
            };
            let reader = shared.clone();
            let turn = shared.history.turn().await;
            let rows = tokio::task::spawn_blocking(move || {
                let _turn = turn;
                usage::finished(&reader.history.reader(), own.as_deref(), before, limit + 1)
            })
            .await;
            let Ok(Ok(mut rows)) = rows else {
                return error(
                    &shared,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "The sessions cannot be read now.",
                );
            };
            let more = rows.len() > limit;
            rows.truncate(limit);
            let next = rows.last().filter(|_| more).map(|row| row.id.to_string());
            let items = rows.iter().map(|row| ended_item(row, &names)).collect();
            (items, next)
        }
        Some(_) => return wrong("state is live or ended."),
    };
    json_response(
        &shared,
        StatusCode::OK,
        json!({ "items": items, "next_cursor": next }),
    )
}

/// The members' names, by the library's id for each and by the id their Macs know.
fn people(fleet: &crate::store::Fleet) -> HashMap<String, String> {
    fleet
        .team
        .contributors()
        .into_iter()
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .chain(
            fleet
                .identities()
                .map(|(key, name)| (crate::secrets::member_id(key), name.to_owned())),
        )
        .collect()
}

/// The sessions under way of member `own`, or everyone's, newest first, each with an id for the
/// time it lasts.
pub(super) fn under_way(
    shared: &Shared,
    fleet: &crate::store::Fleet,
    own: Option<&str>,
) -> Vec<(String, Live)> {
    let ids = fleet.team.member_ids();
    let mut rows: Vec<_> = shared
        .bookings
        .held()
        .into_iter()
        .chain(shared.device_sessions.live())
        .map(|mut live| {
            if let Some(id) = live.facts.member.as_ref().and_then(|id| ids.get(id)) {
                live.facts.member = Some(id.clone());
            }
            live
        })
        .filter(|live| own.is_none_or(|own| live.facts.member.as_deref() == Some(own)))
        .map(|live| {
            let facts = &live.facts;
            let digest = crate::secrets::hash(&format!(
                "tether-hub session {}\n{}\n{}\n{}",
                facts.host, facts.device, facts.booking, live.started
            ));
            (digest[..22].to_owned(), live)
        })
        .collect();
    rows.sort_by(|(a, first), (b, second)| {
        second.started.cmp(&first.started).then_with(|| a.cmp(b))
    });
    rows
}
