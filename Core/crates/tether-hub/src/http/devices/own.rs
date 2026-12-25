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

/// Changes to an existing booking on the page.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    /// How long the booking lasts from the start of its hold; only for `renew`.
    lease_seconds: Option<u64>,
    /// Required for handovers, closing runs and distinguishing bookings with the same id.
    token_id: Option<String>,
    /// Close this token's entire run only if the selected booking still belongs to it.
    confirm_run_id: Option<String>,
}

/// One receipt or the figures of one of the current member's working device tokens.
pub(in crate::http) fn report(shared: &Shared, request: &Request<Incoming>) -> Response<Body> {
    let Some(member) = super::super::member(shared, request.headers()) else {
        return super::super::not_member(shared);
    };
    let Some(id) = request
        .uri()
        .query()
        .and_then(|q| q.strip_prefix("tokenId="))
    else {
        return check(shared);
    };
    let Some(token) = shared
        .own_tokens(&member.key)
        .into_iter()
        .find(|t| t.id == id)
    else {
        return error(shared, StatusCode::NOT_FOUND, "No such device token.");
    };
    match request.uri().path().strip_prefix(BOOKINGS) {
        Some(id) => booking::receipt(shared, token.hash, id),
        None => booking::stats(shared, &token.hash),
    }
}

/// Act on a booking of the member's own token. The caller checked the origin.
pub(in crate::http) async fn booking(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
) -> Response<Body> {
    let headers = request.headers().clone();
    if super::super::member(shared, &headers).is_none() {
        return super::super::not_member(shared);
    }
    let path = request.uri().path().to_owned();
    let Some(rest) = path.strip_prefix(BOOKINGS) else {
        return error(shared, StatusCode::NOT_FOUND, "Nothing here.");
    };
    if let Some(refusal) = super::super::not_json(shared, &request) {
        return refusal;
    }
    if !rest.contains('/') {
        if request.uri().query().is_some()
            || tether_hub_link::dial::booking_timestamp(rest).is_none()
        {
            return check(shared);
        }
        let Some(ask) = super::super::read_typed_json::<booking::PageBooking>(request, 4096).await
        else {
            return check(shared);
        };
        shared.refresh();
        let Some(member) = super::super::member(shared, &headers) else {
            return super::super::not_member(shared);
        };
        let Some(token) = shared
            .own_tokens(&member.key)
            .into_iter()
            .find(|t| t.id == ask.token_id)
        else {
            return error(shared, StatusCode::NOT_FOUND, "No such device token.");
        };
        return ask
            .reserve(
                shared.clone(),
                token.hash,
                secrets::member_id(&member.key),
                rest.to_owned(),
            )
            .await;
    }
    let Some((id, action @ ("cancel" | "renew" | "handover" | "handover/revoke" | "close-run"))) =
        rest.split_once('/')
    else {
        return error(shared, StatusCode::NOT_FOUND, "Nothing here.");
    };
    let explicit = matches!(action, "handover" | "handover/revoke" | "close-run");
    if explicit && headers.contains_key(header::AUTHORIZATION) {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Use your signed-in session without an Authorization header.",
        );
    }
    if explicit && request.uri().query().is_some() {
        return check(shared);
    }
    let Some(change) = super::super::read_typed_json::<Change>(request, 1024).await else {
        return check(shared);
    };
    if explicit && (change.token_id.is_none() || change.lease_seconds.is_some()) {
        return check(shared);
    }
    if (action == "close-run") != change.confirm_run_id.is_some() {
        return check(shared);
    }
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
    if let Some(run) = change.confirm_run_id {
        let Some(created) = tether_hub_link::dial::booking_timestamp(&run) else {
            return check(shared);
        };
        if created > crate::fleet::now() + 30 {
            return check(shared);
        }
        return booking::page_close_run(shared.clone(), (token.hash, id.to_owned()), run, created)
            .await;
    }
    match (action, change.lease_seconds) {
        ("handover" | "handover/revoke", None) => {
            let key = (token.hash, id.to_owned());
            booking::page_handover(shared, key, action == "handover/revoke")
        }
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
/// An explanation can also be limited to one of the member's current device tokens.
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
    let Some(mut fields) = explain::fields(request.uri()) else {
        return error(shared, StatusCode::BAD_REQUEST, "Repeated device filter.");
    };
    let missing = || error(shared, StatusCode::NOT_FOUND, "No such device token.");
    let forbidden = || {
        error(
            shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        )
    };
    let selected = match fields.remove("tokenId") {
        Some(id) => {
            if viewer.account(&shared.fleet().team).is_none() {
                return forbidden();
            }
            let Some(own) = shared
                .own_tokens(&member.key)
                .into_iter()
                .find(|token| id == token.id)
            else {
                return missing();
            };
            Some(own)
        }
        None => None,
    };
    let viewer = selected
        .as_ref()
        .map_or(viewer, |own| Viewer::Token(&own.hash));
    let Some(devices) = visible(shared, viewer, real) else {
        return forbidden();
    };
    let owner = secrets::member_id(&member.key);
    let result = explain::report(shared, devices, fields, viewer, Some(&owner), real).await;
    // Reading a build or its connection history can take time. Discard the report if the
    // token changed hands or the member lost access in the meantime.
    if let Some(own) = selected {
        shared.refresh();
        let Some(current) = super::super::member(shared, request.headers()) else {
            return super::super::not_member(shared);
        };
        if current.key != member.key
            || !shared
                .own_tokens(&current.key)
                .iter()
                .any(|token| token.id == own.id && token.hash == own.hash)
        {
            return missing();
        }
    }
    result
}
