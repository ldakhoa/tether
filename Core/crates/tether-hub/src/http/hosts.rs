//! `POST /api/hosts/<id>/drain`, `/resume` and `/remove`: what `tether hub host` does to a Mac,
//! for an administrator signed in on the fleet page. The fleet file is changed the same way, so
//! the same events are recorded.

use super::*;
use crate::admin::{self, AdminError};

const REFUSED: &str = "Only administrators can pause or remove a Mac.";
const UNKNOWN: &str = "The fleet has no such Mac.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    Drain,
    Resume,
    Remove,
}

pub(super) async fn change(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    id: &str,
    change: Change,
) -> Response<Body> {
    let Some(member) = member(shared, request.headers()) else {
        return not_member(shared);
    };
    let administers = |shared: &Shared| {
        let actor = shared.fleet().team.actor(&member.key);
        actor.is_some_and(|actor| actor.role == accounts::Role::Admin)
    };
    if !administers(shared) {
        return error(shared, StatusCode::FORBIDDEN, REFUSED);
    }
    let fleet = shared.fleet();
    let Some(record) = fleet.hosts.into_iter().find(|record| record.id == id) else {
        return error(shared, StatusCode::NOT_FOUND, UNKNOWN);
    };
    if change == Change::Remove {
        let body = read_json(request).await;
        let confirmed = body.as_ref().and_then(|body| body["confirm"].as_str());
        if confirmed != Some(record.name.as_str()) {
            return error(
                shared,
                StatusCode::BAD_REQUEST,
                "Type the Mac's name to confirm: its token stops working at once.",
            );
        }
        // The body can take its time to arrive, and the administrator may be one no longer.
        shared.refresh();
        if member.cancel.is_cancelled() || !administers(shared) {
            return error(shared, StatusCode::FORBIDDEN, REFUSED);
        }
    }
    let writer = shared.clone();
    let done = tokio::task::spawn_blocking(move || {
        let state = &writer.state;
        let done = match change {
            Change::Drain => admin::drain_agents(state, &record.id, true),
            Change::Resume => admin::drain_agents(state, &record.id, false),
            Change::Remove => admin::remove_host(state, &record.id),
        };
        // Applies it now rather than at the next request.
        writer.refresh();
        done
    })
    .await;
    match done {
        Ok(Ok(record)) => json_response(
            shared,
            StatusCode::OK,
            match change {
                Change::Remove => json!({ "ok": true, "removed": record.id }),
                _ => json!({ "ok": true, "draining": record.drain_agents }),
            },
        ),
        Ok(Err(AdminError::Missing { .. })) => error(shared, StatusCode::NOT_FOUND, UNKNOWN),
        _ => error(
            shared,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The hub could not save the change. Look at its log.",
        ),
    }
}
