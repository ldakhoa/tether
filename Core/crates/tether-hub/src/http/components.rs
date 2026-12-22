//! `/api/components`: iOS runtimes and Android images across the fleet, for a signed-in
//! administrator only. No token reaches it, whatever it was made for.
//!
//! - `GET /api/components`: the hub's settings, what each Mac allows and runs, and what was asked.
//! - `POST /api/components`: asks the chosen Macs to list, install or remove.
//! - `GET /api/components/<id>`: how that request stands.

use super::*;
use crate::components::{Ask, begin, overview};

const REFUSED: &str = "Only administrators can manage iOS runtimes and Android images.";
/// Names of Macs take the most of it.
const MAX_ASK: usize = 64 * 1024;

fn administrator(shared: &Shared, headers: &HeaderMap) -> Result<Member, Response<Body>> {
    shared.refresh();
    let user = member(shared, headers).ok_or_else(|| not_member(shared))?;
    match shared.fleet().team.actor(&user.key) {
        Some(actor) if actor.role == accounts::Role::Admin => Ok(user),
        _ => Err(error(shared, StatusCode::FORBIDDEN, REFUSED)),
    }
}

/// Answers one request below `/api/components`. A POST has passed the check of its origin.
pub(super) async fn handle(shared: &Shared, request: Request<Incoming>) -> Response<Body> {
    let headers = request.headers().clone();
    if let Err(refused) = administrator(shared, &headers) {
        return refused;
    }
    let rest = request.uri().path().strip_prefix("/api/components");
    match (request.method().clone(), rest) {
        (Method::GET, Some("")) => json_response(shared, StatusCode::OK, overview(shared)),
        (Method::GET, Some(id)) => match shared.components.view(id.trim_start_matches('/')) {
            Some(view) => json_response(shared, StatusCode::OK, view),
            None => error(
                shared,
                StatusCode::NOT_FOUND,
                "The hub does not know this request. It forgets old ones, and all when it restarts.",
            ),
        },
        (Method::POST, Some("")) => {
            if let Some(refused) = not_json(shared, &request) {
                return refused;
            }
            let ask = read_json_limit(request, MAX_ASK)
                .await
                .and_then(|body| serde_json::from_value::<Ask>(body).ok());
            // The body may have taken its time: whoever signed out or lost the role since then
            // starts nothing.
            let user = match administrator(shared, &headers) {
                Ok(user) => user,
                Err(refused) => return refused,
            };
            let Some(ask) = ask else {
                return error(
                    shared,
                    StatusCode::BAD_REQUEST,
                    "Check the fields and try again.",
                );
            };
            let actor = crate::secrets::member_id(&user.key);
            match begin(shared, &ask, Some(&actor)) {
                Ok(view) => json_response(shared, StatusCode::ACCEPTED, view),
                Err(refused) => json_response(shared, refused.status, refused.body()),
            }
        }
        _ => error(shared, StatusCode::METHOD_NOT_ALLOWED, "Use GET or POST."),
    }
}
