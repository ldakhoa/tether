//! What each device token holds and waits for, over all Macs.
//!
//! Every claim that passed the hub's checks has one entry here from before it takes a place in a
//! queue until its hold ends. That makes `max_held` in `device-pools.json` a single step: the
//! count and the new entry are made under one lock, so two claims at once cannot both take the
//! last place. The lock is a leaf: nothing else is locked while it is held.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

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
        claims.tokens.entry(new.token.clone()).or_default().push((
            number,
            Claim {
                id: new.id,
                device: new.device,
                run: new.run,
                booking: new.booking,
                held: false,
                principal: new.principal,
            },
        ));
        Ok(Holding {
            claims: self.0.clone(),
            token: new.token,
            number,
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
