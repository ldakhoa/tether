//! What a token may ask about itself and about the devices it may use, without listing them.
use super::*;

pub(super) const TOKEN_PATH: &str = "/api/v1/token";
pub(super) const STATUS_PATH: &str = "/api/v1/status";

/// What this hub does beyond the first version of its API, for a client to look up.
const FEATURES: &[&str] = &[
    tether_hub_link::builder::FEATURE,
    "watch-private",
    "codes",
    "explain-blockers",
    "explain-hosts",
    "booking-release",
    "wait-for-away-mac",
    "token-status",
    "booking-match",
    "booking-events",
    "booking-handover",
    "booking-retention",
    "booking-image-tag",
    "booking-create",
    // `device` and `os` in `match`, `untilMyTurn` and `follows`, and a booking that goes back in
    // line when the Mac that should make its device has no room.
    "booking-borrow",
    // A run ID that says no time, made from a CI service's own IDs, is taken as a run's.
    "ci-run",
    "booking-meta",
    // `allowDownload` in `match`, `download` in a receipt and `downloadable` in an explanation.
    "booking-download",
];

/// `GET /api/v1/token`: the caller's own token.
pub(super) fn describe(shared: &Shared, hash: &str) -> Response<Body> {
    shared.refresh();
    let Some(mut token) = shared.token_status(hash) else {
        return not_allowed(shared, hash);
    };
    let limits = shared.limits();
    token["limits"] = json!({
        "leaseDefault": limits.lease_default,
        "leaseMax": limits.lease_max,
        "leaseIdle": limits.lease_idle,
        "devicesPerAccount": limits.devices_per_account,
        "iosDevicesPerAccount": limits.ios_devices_per_account,
        "androidDevicesPerAccount": limits.android_devices_per_account,
        "queuePerAccount": limits.queue_per_account,
        "queuePerMac": limits.queue_per_mac,
    });
    token["hub"] = json!({"version": env!("CARGO_PKG_VERSION"), "features": FEATURES});
    json_response(shared, StatusCode::OK, token)
}

/// `GET /api/v1/status`: how many Macs and devices the token may use, and how many are free.
pub(super) fn fleet_status(shared: &Shared, hash: &str) -> Response<Body> {
    let hosts = shared.agent_hosts(hash);
    let Some(devices) = targets_of(shared, hash, false) else {
        return not_allowed(shared, hash);
    };
    let count = |state: &str| hosts.iter().filter(|host| host["state"] == state).count();
    let owner = shared.device_principal(hash);
    let (mut free, mut busy, mut unknown) = (0, 0, 0);
    for target in &devices {
        let codes = shared.blockers(
            &target.host,
            &target.device,
            &target.revision,
            owner.as_deref(),
            None,
        );
        match codes.first() {
            None => free += 1,
            Some(Code::LoadUnknown | Code::HostOffline | Code::StaleRevision) => unknown += 1,
            Some(_) => busy += 1,
        }
    }
    json_response(
        shared,
        StatusCode::OK,
        json!({
            "hosts": {"online": count("online"), "paused": count("paused"), "offline": count("offline")},
            "devices": {"total": devices.len(), "free": free, "busy": busy, "unknown": unknown},
            "slots": slots_of(shared, hash, owner.as_deref()),
        }),
    )
}

/// What the token and its account hold and wait for, and what is left of the account's limit. For
/// a person, `token` is all their device tokens together.
pub(super) fn slots_of<'a>(
    shared: &Shared,
    viewer: impl Into<Viewer<'a>>,
    owner: Option<&str>,
) -> Value {
    let limits = shared.limits();
    let viewer = viewer.into();
    let hashes: Vec<String> = match viewer {
        Viewer::Token(hash) => vec![hash.to_owned()],
        Viewer::Person(key) => (shared.own_tokens(key).into_iter())
            .map(|token| token.hash)
            .collect(),
    };
    let (mut token_held, mut token_waiting) = (0, 0);
    for hash in &hashes {
        let (booked, waiting) = shared.bookings.slots(hash);
        let (direct, queued) = shared.direct_holds.of(hash);
        token_held += booked + direct;
        token_waiting += waiting + queued;
    }
    let (held, account_waiting) = owner.map_or((0, 0), |owner| shared.account_slots(owner));
    let left = limits
        .devices_per_account
        .map(|limit| limit.saturating_sub(held));
    // What the token waits for counts toward its own limit (`max_held`), not toward the account's.
    // Each token has that limit for itself, so a person's tokens together have none.
    let own = match viewer {
        Viewer::Token(hash) => (shared.device_token(hash))
            .and_then(|token| shared.max_held(&token))
            .map(|limit| limit.saturating_sub(token_held + token_waiting)),
        Viewer::Person(_) => None,
    };
    json!({
        "token": {
            "held": token_held, "waiting": token_waiting,
            "left": left.into_iter().chain(own).min(),
        },
        "account": {
            "held": held, "waiting": account_waiting, "limit": limits.devices_per_account,
            "left": left, "waitingPerMac": limits.queue_per_account,
        },
    })
}
