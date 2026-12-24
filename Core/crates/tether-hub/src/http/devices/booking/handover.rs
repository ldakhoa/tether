//! Handing one booking to somebody else: a secret that stands for the owner on this booking and
//! on nothing else.
//!
//! A booking has one connection to its device, and one request goes over it at a time. That is
//! what makes "one owner, one order of actions" true, so a second process never joins a hold
//! that is connected. Whoever attaches first, the owner or the guest, takes the one place there
//! is, under the lock of the live bookings; the other hears that the booking is attached. So a
//! booking can be handed over only until somebody attached.
//!
//! The secret ends with the booking, with the owner's token, when the owner attaches, and when
//! it is revoked or replaced. The hub keeps its hash, in memory.
use super::*;
use tether_hub_link::lease::{CHANNEL_PATH, Feature};

pub(in crate::http::devices) const GUEST_PREFIX: &str = "thub_hold_";
/// The routes with which an administrator hands over a booking.
pub(in crate::http) const ADMINISTERED: &str = "/api/operations/bookings/";
const ENDED: &str =
    "This secret is no longer good for a booking. Ask the booking's owner for a new one.";
const ONE_BOOKING: &str =
    "This secret is for one booking: read it, attach, open its screen, renew or cancel it.";

/// Whoever holds the secret of a booking.
#[derive(Clone)]
pub(in crate::http::devices) struct Guest {
    /// The hash of the secret.
    pub secret: String,
    /// What the owner allowed beside the device's tools.
    pub allow: Vec<Feature>,
}

pub(super) struct Handover {
    guest: Guest,
    attached: bool,
}

impl Handover {
    pub(super) fn state(&self) -> &'static str {
        if self.attached { "attached" } else { "open" }
    }

    /// The guest, once it is the one that attached.
    pub(super) fn guest(&self) -> Option<Guest> {
        self.attached.then(|| self.guest.clone())
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Asked {
    #[serde(default)]
    allow: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    Owner,
    Administrator,
}

/// Makes the secret of booking `key`. An earlier one stops working.
pub(super) fn give(shared: &Shared, key: &Key, asked: Asked, by: By) -> Response<Body> {
    let mut allow = Vec::new();
    for name in &asked.allow {
        match Feature::parse(name) {
            // Saving the device is never the guest's.
            Some(feature) if feature != Feature::Baselines && !allow.contains(&feature) => {
                allow.push(feature);
            }
            _ => {
                return error(
                    shared,
                    StatusCode::BAD_REQUEST,
                    "allow takes files, ports, adb, commands, screen and egress, each once.",
                );
            }
        }
    }
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(key) else {
        return no_such_booking(shared);
    };
    let refusal = match entry.over() {
        None if !entry.waits() && entry.status != "reserved" => Some(Code::AlreadyAttached),
        over => over,
    };
    if let Some(code) = refusal {
        return refuse(
            shared,
            StatusCode::CONFLICT,
            code,
            "Booking cannot be handed over.",
            None,
        );
    }
    // Hashed with its prefix, as every token is when it comes in.
    let secret = format!("{GUEST_PREFIX}{}", secrets::random_secret());
    let guest = Guest {
        secret: secrets::hash(&secret),
        allow,
    };
    {
        let mut handed = lock_handed(shared);
        if let Some(earlier) = &entry.handover {
            handed.remove(&earlier.guest.secret);
        }
        handed.insert(guest.secret.clone(), key.clone());
    }
    let answer = json!({
        "secret": secret,
        "allow": guest.allow.iter().map(|feature| feature.name()).collect::<Vec<_>>(),
        "status": entry.status,
    });
    entry.handover = Some(Handover {
        guest,
        attached: false,
    });
    if let Some(facts) = &entry.facts {
        let how = match by {
            By::Owner => "by-owner",
            By::Administrator => "by-administrator",
        };
        crate::operations::bookings::handed_over(shared, facts, how);
    }
    json_response(shared, StatusCode::OK, answer)
}

/// Takes the secret of booking `key` back. A guest that is attached loses the device, so the
/// booking ends. Without a secret nothing happens.
pub(super) fn revoke(shared: &Shared, key: &Key) -> Response<Body> {
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(key) else {
        return no_such_booking(shared);
    };
    if !entry.finished
        && let Some(handover) = entry.handover.take()
    {
        lock_handed(shared).remove(&handover.guest.secret);
        if let Some(facts) = &entry.facts {
            crate::operations::bookings::handed_over(shared, facts, "revoked");
        }
        if handover.attached {
            entry.cancel(shared);
        }
    }
    json_response(shared, StatusCode::OK, entry.receipt(shared))
}

fn lock_handed(shared: &Shared) -> std::sync::MutexGuard<'_, HashMap<String, Key>> {
    (shared.bookings.handed)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Somebody took the booking's one connection. If it was the owner, the secret is good for
/// nothing any more.
pub(super) fn attached(shared: &Shared, entry: &mut Entry, guest: Option<Guest>) {
    match guest {
        Some(_) => {
            if let Some(handover) = &mut entry.handover {
                handover.attached = true;
            }
        }
        None => {
            if let Some(handover) = entry.handover.take() {
                lock_handed(shared).remove(&handover.guest.secret);
            }
        }
    }
}

/// The booking is over, and so is its secret. The receipt still says that there was one.
pub(super) fn end(shared: &Shared, entry: &Entry) {
    if let Some(handover) = &entry.handover {
        lock_handed(shared).remove(&handover.guest.secret);
    }
}

/// Whether `guest` still stands for the owner on the booking of `entry`.
pub(super) fn stands(entry: &Entry, guest: &Guest) -> bool {
    (entry.handover.as_ref()).is_some_and(|handover| handover.guest.secret == guest.secret)
}

/// The refusal of a guest whose secret was taken back while its request was on the way. Asked
/// under the lock with which the request then acts.
pub(super) fn lapsed(
    shared: &Shared,
    entry: &Entry,
    guest: Option<&Guest>,
) -> Option<Response<Body>> {
    guest.is_some_and(|guest| !stands(entry, guest)).then(|| {
        refuse(
            shared,
            StatusCode::FORBIDDEN,
            Code::TokenRevoked,
            ENDED,
            None,
        )
    })
}

/// Answers a request with the secret whose hash is `secret`.
pub(in crate::http::devices) async fn serve(
    shared: Arc<Shared>,
    secret: String,
    request: Request<Incoming>,
) -> Response<Body> {
    let refused = |code, sentence| refuse(&shared, StatusCode::FORBIDDEN, code, sentence, None);
    let known = lock_handed(&shared).get(&secret).cloned();
    let found = known
        .filter(|key| shared.allows_device_agent(&key.0))
        .and_then(|key| {
            let entries = (shared.bookings.live)
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let guest = entries.get(&key)?.handover.as_ref()?.guest.clone();
            (guest.secret == secret).then_some((key, guest))
        });
    let Some((key, guest)) = found else {
        return refused(Code::TokenRevoked, ENDED);
    };
    let path = request.uri().path();
    if path == CHANNEL_PATH {
        return channel::open(shared, secret, request).await;
    }
    let Some(rest) = path.strip_prefix("/api/v1/bookings/") else {
        return refused(Code::WrongScope, ONE_BOOKING);
    };
    let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
    // An ID in this form is a booking's; `active`, `events` and `stats` are not.
    if id != key.1 {
        return if tether_hub_link::dial::booking_timestamp(id).is_some() {
            no_such_booking(&shared)
        } else {
            refused(Code::WrongScope, ONE_BOOKING)
        };
    }
    let allowed = matches!(
        (request.method(), action),
        (&Method::GET, "" | "events" | "attach" | "screen") | (&Method::POST, "renew" | "cancel")
    );
    if !allowed {
        return refused(Code::WrongScope, ONE_BOOKING);
    }
    handle(shared, key.0, request, Some(guest)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Administered {
    /// The token that made the booking: two tokens may use the same ID.
    token_id: String,
}

/// `POST /api/operations/bookings/{id}/handover` and `/handover/revoke`, for an administrator
/// who is signed in on the dashboard. No token may do this. Files, ports and the screen socket
/// stay the owner's to allow, so this secret opens none of them.
pub(in crate::http) async fn administer(
    shared: &Shared,
    request: Request<Incoming>,
) -> Response<Body> {
    let only = || {
        error(
            shared,
            StatusCode::FORBIDDEN,
            "Only a signed-in administrator can hand over a booking.",
        )
    };
    let headers = request.headers();
    if headers.contains_key(header::AUTHORIZATION)
        || !super::super::super::same_origin(shared, headers)
    {
        return only();
    }
    let Some(member) = super::super::super::member(shared, headers) else {
        return super::super::super::not_member(shared);
    };
    shared.refresh();
    if (shared.fleet().team)
        .actor(&member.key)
        .is_none_or(|actor| actor.role != crate::accounts::Role::Admin)
    {
        return only();
    }
    let route = (request.uri().path())
        .strip_prefix(ADMINISTERED)
        .and_then(|rest| rest.split_once('/'));
    let (id, revokes) = match route {
        Some((id, "handover")) => (id.to_owned(), false),
        Some((id, "handover/revoke")) => (id.to_owned(), true),
        _ => return error(shared, StatusCode::NOT_FOUND, "Nothing here."),
    };
    if let Some(refusal) = super::super::super::not_json(shared, &request) {
        return refusal;
    }
    let Some(asked) = super::super::super::read_typed_json::<Administered>(request, 1024).await
    else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Send tokenId, the token that made the booking.",
        );
    };
    let key = {
        let entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .find(|((_, own), entry)| {
                *own == id
                    && (entry.facts.as_ref()).is_some_and(|facts| {
                        facts.token.as_deref() == Some(asked.token_id.as_str())
                    })
            })
            .map(|(key, _)| key.clone())
    };
    let Some(key) = key else {
        return no_such_booking(shared);
    };
    if revokes {
        return revoke(shared, &key);
    }
    give(shared, &key, Asked::default(), By::Administrator)
}
