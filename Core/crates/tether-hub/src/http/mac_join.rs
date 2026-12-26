//! `POST /api/v1/hosts/join`: a Mac exchanges the secret of its link for its host token
//! ([`tether_hub_link::mac_join`]).

use super::*;
use crate::admin::{self, AdminError};
use crate::journal::{Detail, Event};

/// `tether join` has no cookie and no token. A request that names an origin comes from a page,
/// and only this hub's own may ask.
pub(super) async fn join(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    if request.headers().contains_key(header::ORIGIN) && !same_origin(shared, request.headers()) {
        let (headers, path) = (request.headers(), request.uri().path());
        return refusals::origin(shared, headers, peer.sender(headers), path, false);
    }
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
    let client = peer.client(request.headers());
    let body = read_json(request).await;
    let secret = (body.as_ref())
        .and_then(serde_json::Value::as_object)
        .filter(|fields| fields.len() == 1)
        .and_then(|fields| fields.get("secret")?.as_str());
    let Some(secret) = secret else {
        return error(shared, StatusCode::BAD_REQUEST, "Send the link's secret.");
    };
    let Some(_turn) = shared.sign_ins.stranger_turn(client).await else {
        return account_error(shared, accounts::Error::Busy(1));
    };
    shared.refresh();
    // A guess ends here, without taking the state folder's lock.
    if !admin::has_link(&shared.fleet(), secret) {
        return error(shared, StatusCode::FORBIDDEN, &AdminError::Link.to_string());
    }
    let (writer, secret) = (shared.clone(), secret.to_owned());
    let joined = tokio::task::spawn_blocking(move || {
        let connected = |id: &str| writer.connected_hosts().iter().any(|host| host == id);
        let joined = admin::join_with_link(&writer.state, &secret, connected);
        if joined.is_ok() {
            writer.refresh();
        }
        joined
    })
    .await;
    let (record, token) = match joined {
        Ok(Ok(joined)) => joined,
        Ok(Err(refused)) => {
            let status = match refused {
                AdminError::Connected(_) => StatusCode::CONFLICT,
                AdminError::Io(_) => {
                    crate::log(&format!("a Mac could not join with its link: {refused}"));
                    return error(
                        shared,
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "The hub could not save this. Its operator finds the reason in the hub's log.",
                    );
                }
                _ => StatusCode::FORBIDDEN,
            };
            return error(shared, status, &refused.to_string());
        }
        Err(_) => {
            return error(
                shared,
                StatusCode::INTERNAL_SERVER_ERROR,
                "The hub stopped while it answered.",
            );
        }
    };
    shared.notices.events.record_detail(
        Event::AdminChanged,
        None,
        Detail::mac(&record.id, Some(&record.name)).reason("host-join"),
    );
    json_response(
        shared,
        StatusCode::OK,
        json!({"host": {"id": record.id, "name": record.name}, "token": token}),
    )
}
