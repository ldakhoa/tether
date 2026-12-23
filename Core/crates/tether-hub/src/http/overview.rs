//! `GET /api/account/overview`: the fleet in numbers for a signed-in member, from memory.

use super::*;

/// The most of a member's waiting bookings the answer lists.
const WAITING: usize = 200;

pub(super) fn get(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    let Some(member) = member(shared, headers) else {
        return not_member(shared);
    };
    shared.refresh();
    let fleet = shared.fleet();
    // Someone who joined by a shared invitation has no account, and is known as their Macs know
    // them.
    let own = (fleet.team.actor(&member.key)).map_or_else(|| member.id.clone(), |actor| actor.id);
    let at = crate::fleet::now();
    let (waiting, mine) = shared.bookings.waiting_of(shared, &own, WAITING);
    let mine: Vec<_> = mine
        .into_iter()
        .map(|(facts, created, position)| {
            let host = fleet.hosts.iter().find(|record| record.id == facts.host);
            let mut item = json!({
                "booking": facts.booking, "host_id": facts.mac(),
                "host": host.map(|record| &record.name).or(facts.label.as_ref()),
                "device_id": facts.held(), "device": facts.name, "model": facts.model,
                "platform": facts.platform, "run_id": facts.run, "created": created,
                "position": position, "waiting_seconds": (at - created).max(0),
                "label": facts.purpose,
            });
            if let Some(agent) = &facts.agent {
                item["agentLabel"] = json!(agent);
            }
            item
        })
        .collect();
    let live = sessions::under_way(shared, &fleet, None);
    let own_live = live
        .iter()
        .filter(|(_, live)| live.facts.member.as_deref() == Some(own.as_str()))
        .count();
    let mut answer = shared.tally();
    answer["waiting"] = json!({ "total": waiting, "mine": mine });
    answer["sessions"] = json!({ "live": live.len(), "mine": own_live });
    answer["now"] = json!(at);
    json_response(shared, StatusCode::OK, answer)
}
