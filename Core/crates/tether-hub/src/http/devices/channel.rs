//! Lease channels through the hub.
//!
//! A client that holds a device asks for a channel with the request
//! [`tether_hub_link::lease::TOOL`] on its attach circuit. The hub answers it itself: it makes a
//! random key, keeps only the key's hash, bound to the token, the hold (Mac connection, device,
//! revision, agent circuit) and what the hold may do, and gives the key to the client once. The
//! client opens [`lease::CHANNEL_PATH`] with the same token and the key in [`KEY_HEADER`]; the hub
//! checks both, asks the Mac to dial a circuit for the channel, and splices the two byte streams
//! without reading or keeping them (TLS ends at the hub, which only forwards the bytes). A hold
//! has at most one channel at a time; once it has ended, or never opened, the client may ask for
//! a new key and channel. Every channel ends when the attach circuit's relay ends for any reason:
//! release, expiry, revocation, drain, the Mac's link or the hub's shutdown.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use http::{Request, Response, StatusCode};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tether_hub_link::WsByteStream;
use tether_hub_link::agent::Reply;
use tether_hub_link::lease::activity::Activity;
use tether_hub_link::lease::{self, Feature, KEY_HEADER};
use tether_hub_link::protocol::{MAX_CIRCUIT_CHUNK, websocket_config};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_util::sync::CancellationToken;

use super::super::{Body, ConnectionPermit, Shared, error, switching, websocket_accept};
use crate::fleet::ChannelTarget;
use crate::secrets;

/// The most keys the hub keeps at once. One per hold at most; a hold has one agent circuit, so
/// the hub's circuit limits bound this far lower.
const MAX_KEYS: usize = 4096;

/// What a client hears for a key that is not this token's, was used, or whose hold ended. One
/// sentence for all, so the answer tells nobody which.
const KEY_REFUSED: &str =
    "This channel key is not valid for this token, or its hold ended. Ask for a channel again.";
/// What a client hears when the pool forbids a lease channel.
const POOL_FORBIDS: &str = "The hub's operator does not allow files, ports, commands or adb on these devices. Ask them to add \"files\", \"ports\", \"commands\" or \"adb\" to the pool's allow list.";
/// What a client hears when only the pool's port list keeps a Mac too old to check it from
/// offering anything.
const PORTS_UNCHECKED: &str = "The pool of this Mac names the ports agents may use, and the Mac runs a Tether that cannot check them. Ask its owner to update Tether, or the hub's operator to remove the list.";
/// What a client hears on a held lab phone: the phone keeps nothing from a hold.
const LAB_PHONE: &str = "Files, ports and adb are not available on a lab phone.";
/// What a guest hears when the booking's owner did not hand over anything its lease channel offers.
const OWNER_FORBIDS: &str = "The booking's owner did not allow files, ports, commands or adb. Ask them to hand it over again with what you need.";
const ALREADY_OPEN: &str =
    "This hold has a channel open. Use it, or close it and ask for a channel again.";
const NO_HOLD: &str = "The hold is not ready for a channel. Connect to the device again.";

struct Key {
    token: String,
    target: ChannelTarget,
    allow: Vec<Feature>,
    scope: u64,
    cancel: CancellationToken,
    activity: Activity,
}

#[derive(Default)]
struct Keys {
    /// Keys not used yet, by hash. A key is removed when a channel opens with it.
    unused: HashMap<String, Key>,
    /// The scopes (holds) whose channel is opening or open.
    open: HashSet<u64>,
}

/// The keys the hub gave out, by hash, and the holds with a channel.
#[derive(Default)]
pub(crate) struct LeaseKeys {
    keys: Mutex<Keys>,
    next_scope: std::sync::atomic::AtomicU64,
}

impl LeaseKeys {
    fn lock(&self) -> MutexGuard<'_, Keys> {
        self.keys
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Marks a hold's channel as opening or open while it lives.
struct Open {
    shared: Arc<Shared>,
    scope: u64,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.shared.lease_keys.lock().open.remove(&self.scope);
    }
}

/// The life of one attach circuit's relay. Dropping it forgets every key it gave out and ends
/// its channel.
pub(super) struct Scope {
    shared: Arc<Shared>,
    id: u64,
    cancel: CancellationToken,
    activity: Activity,
}

impl Scope {
    pub(super) fn new(shared: &Arc<Shared>) -> Self {
        let id = shared
            .lease_keys
            .next_scope
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            shared: shared.clone(),
            id,
            cancel: shared.shutdown.child_token(),
            activity: Activity::default(),
        }
    }

    /// When this hold last did something through its channel, as its Mac reports it.
    pub(super) fn activity(&self) -> &Activity {
        &self.activity
    }

    /// Where the hold's screen is reached. It ends with this scope and counts as its activity.
    pub(super) fn screen(
        &self,
        summary: &Value,
        lease: &crate::fleet::AgentLease<'_>,
    ) -> Option<super::screen::Doorway> {
        Some(super::screen::Doorway {
            target: lease.channel_target()?,
            cancel: self.cancel.clone(),
            activity: self.activity.clone(),
            lab: summary["lab"].is_object(),
            android: is_android(summary),
            open: Default::default(),
        })
    }
}

fn is_android(summary: &Value) -> bool {
    summary["platform"]
        .as_str()
        .is_some_and(|platform| platform.eq_ignore_ascii_case("android"))
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.shared
            .lease_keys
            .lock()
            .unused
            .retain(|_, key| key.scope != self.id);
    }
}

/// Answer the client's request for a channel on the hold `lease` of device `summary`. The bearer
/// `hash` opens it. `guest` is what the owner allowed whoever holds the device in their place.
pub(super) fn grant(
    scope: &Scope,
    hash: &str,
    guest: Option<&[Feature]>,
    summary: &Value,
    lease: &crate::fleet::AgentLease<'_>,
) -> Reply {
    let failed = |message: &str| Reply::Failed {
        message: message.into(),
    };
    if summary["lab"].is_object() {
        return failed(LAB_PHONE);
    }
    let Some(target) = lease.channel_target() else {
        return failed(NO_HOLD);
    };
    // What the Mac offers, narrowed by its pool: never the device row's capabilities, which the
    // Mac wrote.
    let android = is_android(summary);
    let (mut allow, metro_port) = scope.shared.lease_permissions(&target, android);
    allow.retain(|feature| feature.is_in_channel());
    if let Some(guest) = guest
        && !allow.is_empty()
    {
        allow.retain(|feature| guest.contains(feature));
        if allow.is_empty() {
            return failed(OWNER_FORBIDS);
        }
    }
    if allow.is_empty() {
        let in_channel =
            |feature: Feature| feature.is_in_channel() && (android || !feature.is_android_only());
        return failed(if scope.shared.lease_ports_unchecked(&target) {
            PORTS_UNCHECKED
        } else if scope.shared.lease_offered(&target.host, in_channel) {
            POOL_FORBIDS
        } else if scope.shared.is_without_a_mac(&target.host) {
            lease::NOT_ON_LINUX
        } else {
            lease::OLD_OR_CLOSED_MAC
        });
    }
    let key = secrets::random_secret();
    {
        let mut keys = scope.shared.lease_keys.lock();
        if keys.open.contains(&scope.id) {
            return failed(ALREADY_OPEN);
        }
        // A new key replaces one this hold has not used.
        keys.unused.retain(|_, key| key.scope != scope.id);
        if keys.unused.len() >= MAX_KEYS {
            return failed("The hub has too many channels open. Try again later.");
        }
        keys.unused.insert(
            secrets::hash(&key),
            Key {
                token: hash.to_owned(),
                target,
                allow: allow.clone(),
                scope: scope.id,
                cancel: scope.cancel.clone(),
                activity: scope.activity.clone(),
            },
        );
    }
    let metro =
        metro_port && allow.contains(&Feature::Ports) && super::booking::metro::supported(summary);
    let grant = lease::Grant { key, allow, metro };
    Reply::Done {
        text: serde_json::to_string(&grant).expect("a grant serializes"),
    }
}

/// `GET /api/v1/lease/channel`: the channel of the hold whose key the request carries.
pub(super) async fn open(
    shared: Arc<Shared>,
    hash: String,
    mut request: Request<Incoming>,
) -> Response<Body> {
    let Some(accept) = websocket_accept(request.headers()) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Expected a WebSocket.");
    };
    let mut values = request.headers().get_all(KEY_HEADER).iter();
    let key = match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok().filter(|key| secrets::well_formed(key)),
        _ => None,
    };
    let Some(key) = key else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Send the channel key from lease_channel in the tether-lease-key header.",
        );
    };
    let found = {
        let mut keys = shared.lease_keys.lock();
        let key = secrets::hash(key);
        match keys.unused.get(&key) {
            Some(entry) if entry.token == hash && !entry.cancel.is_cancelled() => {
                let entry = keys.unused.remove(&key).expect("found above");
                // A key is used once; its hold has one channel at a time.
                keys.open.insert(entry.scope).then_some(entry)
            }
            _ => None,
        }
    };
    let Some(Key {
        target,
        allow,
        scope,
        cancel,
        activity,
        ..
    }) = found
    else {
        return error(&shared, StatusCode::FORBIDDEN, KEY_REFUSED);
    };
    let open = Open {
        shared: shared.clone(),
        scope,
    };
    if !shared.lease_current(&target) {
        return error(&shared, StatusCode::FORBIDDEN, KEY_REFUSED);
    }
    let upgrade = hyper::upgrade::on(&mut request);
    let permit = request.extensions().get::<ConnectionPermit>().cloned();
    let circuit = tokio::select! {
        () = cancel.cancelled() => return error(&shared, StatusCode::FORBIDDEN, KEY_REFUSED),
        circuit = shared.open_lease_channel(&target, allow, cancel.clone()) => circuit,
    };
    let Ok(circuit) = circuit else {
        return error(
            &shared,
            StatusCode::GATEWAY_TIMEOUT,
            "The Mac did not open the channel. An operation of this hold may still be running on the device; try again when it ended.",
        );
    };
    let host_cancel = shared.host_cancel(&target.host).unwrap_or_default();
    let watched = shared.clone();
    tokio::spawn(async move {
        let _open = open;
        let _permit = permit;
        let _mac_permit = circuit.permit;
        let Ok(Ok(upgraded)) = tokio::time::timeout(Duration::from_secs(5), upgrade).await else {
            return;
        };
        let client = WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            Some(websocket_config()),
        )
        .await;
        let mut client = WsByteStream::new(client);
        // Only the Mac knows a transfer from the traffic of a port rule, which must not keep the
        // hold from going idle.
        let mut mac = WsByteStream::new(circuit.socket).heeding(activity);
        // The hold can end between polls of the relay; check it here as well.
        let held = async {
            while watched.lease_current(&target) {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            _ = tokio::io::copy_bidirectional_with_sizes(
                &mut client, &mut mac, MAX_CIRCUIT_CHUNK, MAX_CIRCUIT_CHUNK,
            ) => {}
            () = cancel.cancelled() => {}
            () = host_cancel.cancelled() => {}
            () = held => {}
        }
    });
    switching(accept)
}
