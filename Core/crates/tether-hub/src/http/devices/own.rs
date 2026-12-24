//! What a person signed in on the page sees and does with their own device tokens: the bookings
//! those hold and wait for, and the devices, systems and saved devices they may use.
//!
//! "Own" is what the fleet's accounts say of the person now, asked again for every request.
//! Whatever is somebody else's is answered as something that does not exist, to an administrator
//! too: ending other people's holds has a route of its own.

use super::*;

use crate::fleet::viewer::Own;

/// What the path of one booking starts with.
const BOOKINGS: &str = "/api/account/bookings/";

/// `GET /api/account/bookings`.
pub(in crate::http) fn bookings(shared: &Shared, headers: &http::HeaderMap) -> Response<Body> {
    let Some(member) = super::super::member(shared, headers) else {
        return super::super::not_member(shared);
    };
    let (mut items, mut direct) = (Vec::new(), Vec::new());
    for token in shared.own_tokens(&member.key) {
        let named = |mut row: Value| {
            row["token"] = json!({"id": token.id, "name": token.name});
            row
        };
        let (booked, held) = booking::active_rows(shared, &token.hash, None);
        items.extend(booked.into_iter().map(named));
        direct.extend(held.into_iter().map(named));
    }
    json_response(
        shared,
        StatusCode::OK,
        json!({"items": items, "direct": direct}),
    )
}

/// The body of both changes.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    /// How long the booking lasts from the start of its hold; only for `renew`.
    lease_seconds: Option<u64>,
    /// The id of the token that made the booking. Needed only when two tokens of the person made
    /// bookings with the same id.
    token_id: Option<String>,
}

/// `POST /api/account/bookings/<id>/cancel` and `/renew`. The caller checked the origin.
pub(in crate::http) async fn booking(
    shared: &Shared,
    request: Request<Incoming>,
) -> Response<Body> {
    let headers = request.headers().clone();
    if super::super::member(shared, &headers).is_none() {
        return super::super::not_member(shared);
    }
    let path = request.uri().path().to_owned();
    let Some((id, action @ ("cancel" | "renew"))) =
        (path.strip_prefix(BOOKINGS)).and_then(|rest| rest.split_once('/'))
    else {
        return error(shared, StatusCode::NOT_FOUND, "Nothing here.");
    };
    if let Some(refusal) = super::super::not_json(shared, &request) {
        return refusal;
    }
    let Some(change) = super::super::read_typed_json::<Change>(request, 1024).await else {
        return check(shared);
    };
    // Asked after the body, which may have taken its time.
    shared.refresh();
    let Some(member) = super::super::member(shared, &headers) else {
        return super::super::not_member(shared);
    };
    let wanted = |token: &Own| {
        change.token_id.as_ref().is_none_or(|id| *id == token.id)
            && booking::knows(shared, &token.hash, id)
    };
    let mut mine = shared.own_tokens(&member.key).into_iter().filter(wanted);
    let Some(token) = mine.next() else {
        return booking::no_such_booking(shared);
    };
    if mine.next().is_some() {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Two of your tokens have a booking with this ID. Name one with tokenId.",
        );
    }
    match (action, change.lease_seconds) {
        ("cancel", None) => booking::cancel(shared, &token.hash, id),
        ("renew", Some(0)) => refuse(
            shared,
            StatusCode::BAD_REQUEST,
            Code::InvalidLength,
            "Check the booking ID and parameters.",
            None,
        ),
        ("renew", Some(seconds)) => {
            booking::renew(shared, &(token.hash, id.to_owned()), seconds, None)
        }
        _ => check(shared),
    }
}

fn check(shared: &Shared) -> Response<Body> {
    error(
        shared,
        StatusCode::BAD_REQUEST,
        "Check the booking ID and parameters.",
    )
}

/// `GET /api/account/devices/explain`, `/api/account/catalog` and `/api/account/baselines`: what
/// `/api/v1/devices/explain`, `/api/v1/catalog` and `/api/v1/baselines` answer a device token, for
/// all device tokens of the person together. A person without one reads what a new one could use.
pub(in crate::http) async fn read(
    shared: &Arc<Shared>,
    request: &Request<Incoming>,
) -> Response<Body> {
    let Some(member) = super::super::member(shared, request.headers()) else {
        return super::super::not_member(shared);
    };
    let viewer = Viewer::Person(&member.key);
    match request.uri().path() {
        "/api/account/catalog" => return catalog::list(shared, viewer, request.uri()),
        "/api/account/baselines" => return baselines::list(shared, viewer),
        _ => {}
    }
    let Some(real) = real_devices(request.headers()) else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Invalid real device request.",
        );
    };
    if real && !shared.has_device_pools() {
        return refuse(
            shared,
            StatusCode::FORBIDDEN,
            Code::PoolRefused,
            REAL_NEEDS_POOL,
            None,
        );
    }
    let Some(devices) = visible(shared, viewer, real) else {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        );
    };
    let Some(fields) = explain::fields(request.uri()) else {
        return error(shared, StatusCode::BAD_REQUEST, "Repeated device filter.");
    };
    let owner = secrets::member_id(&member.key);
    explain::report(shared, devices, fields, viewer, Some(&owner), real).await
}
