//! What each device token holds and waits for, over all Macs.
//!
//! Every claim that passed the hub's checks has one entry here from before it takes a place in a
//! queue until its hold ends. That makes `max_held` in `device-pools.json` a single step: the
//! count and the new entry are made under one lock, so two claims at once cannot both take the
//! last place. The lock is a leaf: nothing else is locked while it is held.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// The most claims a refusal lists.
const LISTED: usize = 16;

#[derive(Debug)]
struct Claim {
    /// The id of the booking or the direct connection.
    id: String,
    /// What the device is called, if the claim is for one device.
    device: Option<String>,
    run: Option<String>,
    booking: bool,
    held: bool,
    principal: String,
    /// When the claim was counted, and once it has its device, when it got it.
    since: i64,
    /// Whether a direct connection said that it runs a flow.
    flow: bool,
    /// The name the caller's agent gave itself. Never written to the event history.
    agent: Option<String>,
    operator: Arc<OperatorEnd>,
}

/// How an administrator ends a direct connection: whoever serves it waits for `asked`.
#[derive(Debug, Default)]
pub(crate) struct OperatorEnd {
    asked: CancellationToken,
    /// The administrator's words for the holder, if they gave any.
    reason: OnceLock<String>,
    /// The device whose Mac was asked for the connection. It stays readable after the connection
    /// ended, when only the Mac can still say whether the device is free.
    place: OnceLock<Place>,
}

impl OperatorEnd {
    /// Ends the connection. The words of the first administrator who asks stay.
    pub(crate) fn ask(&self, reason: Option<&str>) {
        if let Some(reason) = reason
            && !self.asked.is_cancelled()
        {
            let _ = self.reason.set(reason.to_owned());
        }
        self.asked.cancel();
    }

    pub(crate) fn is_asked(&self) -> bool {
        self.asked.is_cancelled()
    }

    /// The device the connection has, or had, from the moment its Mac was asked. None says that
    /// no Mac knows of the connection.
    pub(crate) fn place(&self) -> Option<&Place> {
        self.place.get()
    }

    pub(crate) async fn asked(&self) {
        self.asked.cancelled().await;
    }

    /// What the client is told.
    pub(crate) fn message(&self) -> String {
        tether_hub_link::administration::ended_message(self.reason.get().map(String::as_str))
    }
}

/// The device a direct connection holds or is about to get, and what is known of the end of that
/// hold.
#[derive(Clone)]
pub(crate) struct Place {
    pub host: String,
    pub device: String,
    pub until: Option<tokio::time::Instant>,
    pub release: Arc<super::Release>,
}

impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Place")
            .field("host", &self.host)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// A direct connection that holds a device or waits for one, as an administrator sees it.
#[derive(Clone, Debug)]
pub(crate) struct Connection {
    pub token: String,
    pub id: String,
    /// What the device is called, if the claim is for one device.
    pub name: Option<String>,
    pub since: i64,
    pub flow: bool,
    /// The name the caller's agent gave itself.
    pub agent: Option<String>,
    pub operator: Arc<OperatorEnd>,
}

/// The claims of every token, by the token's id and the order they were made in.
#[derive(Debug, Default)]
pub(crate) struct Holders(Arc<Mutex<Claims>>);

#[derive(Debug, Default)]
struct Claims {
    next: u64,
    tokens: HashMap<String, Vec<(u64, Claim)>>,
}

/// A new claim, before it is counted.
#[derive(Clone, Debug)]
pub(crate) struct NewClaim {
    pub token: String,
    pub principal: String,
    pub id: String,
    pub device: Option<String>,
    pub run: Option<String>,
    pub booking: bool,
    /// Whether a direct connection said that it runs a flow.
    pub flow: bool,
    /// The name a direct connection's agent gave itself. A booking keeps its own.
    pub agent: Option<String>,
}

/// A token holds and waits for as many devices as it may.
#[derive(Debug)]
pub(crate) struct Full {
    pub limit: usize,
    pub total: usize,
    pub held: Vec<Value>,
}

/// One counted claim. It ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Holding {
    claims: Arc<Mutex<Claims>>,
    token: String,
    number: u64,
    operator: Arc<OperatorEnd>,
}

fn lock(claims: &Mutex<Claims>) -> std::sync::MutexGuard<'_, Claims> {
    claims.lock().unwrap_or_else(|e| e.into_inner())
}

impl Holders {
    /// Whether a claim of `token` would pass `limit` now. Only [`Self::claim`] decides.
    pub(crate) fn check(&self, token: &str, limit: Option<usize>) -> Result<(), Full> {
        room(&lock(&self.0), token, limit)
    }

    /// Counts the claim, unless the token is at `limit`.
    pub(crate) fn claim(&self, new: NewClaim, limit: Option<usize>) -> Result<Holding, Full> {
        let mut claims = lock(&self.0);
        room(&claims, &new.token, limit)?;
        claims.next += 1;
        let number = claims.next;
        let operator = Arc::<OperatorEnd>::default();
        claims.tokens.entry(new.token.clone()).or_default().push((
            number,
            Claim {
                id: new.id,
                device: new.device,
                run: new.run,
                booking: new.booking,
                held: false,
                principal: new.principal,
                since: super::now(),
                flow: new.flow,
                agent: new.agent,
                operator: operator.clone(),
            },
        ));
        Ok(Holding {
            claims: self.0.clone(),
            token: new.token,
            number,
            operator,
        })
    }

    /// The direct connections, without the bookings, which the booking table lists.
    pub(crate) fn connections(&self) -> Vec<Connection> {
        let claims = lock(&self.0);
        let all = (claims.tokens.iter())
            .flat_map(|(token, list)| list.iter().map(move |(_, claim)| (token, claim)));
        all.filter(|(_, claim)| !claim.booking)
            .map(|(token, claim)| Connection {
                token: token.clone(),
                id: claim.id.clone(),
                name: claim.device.clone(),
                since: claim.since,
                flow: claim.flow,
                agent: claim.agent.clone(),
                operator: claim.operator.clone(),
            })
            .collect()
    }

    /// Whether the direct connection `id` of `token` still holds or waits.
    pub(crate) fn connected(&self, token: &str, id: &str) -> bool {
        (lock(&self.0).tokens.get(token)).is_some_and(|list| {
            list.iter()
                .any(|(_, claim)| !claim.booking && claim.id == id)
        })
    }

    /// How many devices the token and its account hold now, without what they wait for.
    pub(crate) fn holding(&self, token: &str, principal: &str) -> (usize, usize) {
        let claims = lock(&self.0);
        let of_token = claims.tokens.get(token).map_or(0, |list| {
            list.iter().filter(|(_, claim)| claim.held).count()
        });
        let of_member = claims
            .tokens
            .values()
            .flatten()
            .filter(|(_, claim)| claim.held && claim.principal == principal)
            .count();
        (of_token, of_member)
    }
}

fn room(claims: &Claims, token: &str, limit: Option<usize>) -> Result<(), Full> {
    let Some(limit) = limit else { return Ok(()) };
    let list = claims.tokens.get(token).map_or(&[][..], Vec::as_slice);
    if list.len() < limit {
        return Ok(());
    }
    Err(Full {
        limit,
        total: list.len(),
        held: list
            .iter()
            .take(LISTED)
            .map(|(_, claim)| {
                json!({
                    "id": claim.id,
                    "label": claim.device,
                    "runId": claim.run,
                    "kind": if claim.booking { "booking" } else { "connect" },
                    "state": if claim.held { "held" } else { "waiting" },
                })
            })
            .collect(),
    })
}

impl Holding {
    /// How an administrator ends this claim.
    pub(crate) fn operator(&self) -> Arc<OperatorEnd> {
        self.operator.clone()
    }

    /// The Mac was asked for the device at `place`, for this direct connection.
    pub(crate) fn placed(&self, place: Place) {
        let mut claims = lock(&self.claims);
        if let Some((_, claim)) = claims
            .tokens
            .get_mut(&self.token)
            .and_then(|list| list.iter_mut().find(|(number, _)| *number == self.number))
        {
            claim.since = super::now();
        }
        drop(claims);
        let _ = self.operator.place.set(place);
    }

    /// The claim got its device, called `device`.
    pub(crate) fn granted(&self, device: Option<&str>) {
        let mut claims = lock(&self.claims);
        if let Some((_, claim)) = claims
            .tokens
            .get_mut(&self.token)
            .and_then(|list| list.iter_mut().find(|(number, _)| *number == self.number))
        {
            claim.held = true;
            if let Some(device) = device {
                claim.device = Some(device.to_owned());
            }
        }
    }
}

impl Drop for Holding {
    fn drop(&mut self) {
        let mut claims = lock(&self.claims);
        if let Some(list) = claims.tokens.get_mut(&self.token) {
            list.retain(|(number, _)| *number != self.number);
            if list.is_empty() {
                claims.tokens.remove(&self.token);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(token: &str, id: &str) -> NewClaim {
        NewClaim {
            token: token.into(),
            principal: "m_test".into(),
            id: id.into(),
            device: Some("Test iPhone".into()),
            run: None,
            booking: true,
            flow: false,
            agent: None,
        }
    }

    #[test]
    fn two_claims_at_once_share_a_limit_of_one() {
        let holders = Holders::default();
        let start = std::sync::Barrier::new(16);
        let results: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..16)
                .map(|n| {
                    let (holders, start) = (&holders, &start);
                    scope.spawn(move || {
                        start.wait();
                        holders.claim(new("a", &n.to_string()), Some(1))
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        // Another token is not concerned, and letting go makes room.
        assert!(holders.claim(new("b", "1"), Some(1)).is_ok());
        drop(results);
        assert!(holders.claim(new("a", "next"), Some(1)).is_ok());
        assert!(lock(&holders.0).tokens.is_empty());
    }

    #[test]
    fn an_administrator_sees_direct_connections_and_ends_one_with_the_first_reason() {
        let holders = Holders::default();
        let booking = holders.claim(new("a", "b_1"), None).unwrap();
        let direct = holders
            .claim(
                NewClaim {
                    booking: false,
                    agent: Some("Test agent".into()),
                    ..new("a", "c_1")
                },
                None,
            )
            .unwrap();
        let listed = holders.connections();
        assert_eq!(listed.len(), 1, "the booking table lists the bookings");
        assert_eq!(
            (listed[0].token.as_str(), listed[0].id.as_str()),
            ("a", "c_1")
        );
        assert_eq!(listed[0].agent.as_deref(), Some("Test agent"));
        assert!(listed[0].operator.place().is_none());
        direct.placed(Place {
            host: "studio-mac".into(),
            device: "d1".into(),
            until: None,
            release: Default::default(),
        });
        let place = listed[0].operator.place().unwrap();
        assert_eq!(
            (place.host.as_str(), place.device.as_str()),
            ("studio-mac", "d1")
        );

        assert!(!direct.operator().is_asked());
        listed[0].operator.ask(Some("Needed for a release"));
        listed[0].operator.ask(Some("Another reason"));
        assert!(direct.operator().is_asked());
        assert!(direct.operator().message().contains("Needed for a release"));
        assert!(!booking.operator().is_asked());
        assert!(holders.connected("a", "c_1"));
        drop(direct);
        assert!(!holders.connected("a", "c_1"));
        assert!(!holders.connected("a", "b_1"), "a booking is no connection");
    }

    #[test]
    fn a_refusal_lists_what_is_held_and_waited_for_and_is_bounded() {
        let holders = Holders::default();
        let kept: Vec<_> = (0..40)
            .map(|n| holders.claim(new("a", &n.to_string()), None).unwrap())
            .collect();
        kept[0].granted(None);
        let full = holders.check("a", Some(40)).unwrap_err();
        assert_eq!((full.limit, full.total, full.held.len()), (40, 40, LISTED));
        assert_eq!(full.held[0]["id"], "0");
        assert_eq!(full.held[0]["label"], "Test iPhone");
        assert_eq!(full.held[0]["state"], "held");
        assert_eq!(full.held[1]["state"], "waiting");
        assert!(holders.check("a", Some(41)).is_ok());
        assert_eq!(holders.holding("a", "m_test"), (1, 1));
        assert_eq!(holders.holding("b", "m_test"), (0, 1));
    }
}
