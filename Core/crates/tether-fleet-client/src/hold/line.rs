//! The wait of `borrow`: a booking that stands in line until it is its turn, and what the person
//! or the agent at the other end hears meanwhile.
//!
//! The hub keeps the place of a booking whose client asks for its status, so asking is what this
//! does. A hub that restarts ends its bookings: this one books again and names the booking it had,
//! which gives it back its place. A hub that cannot be reached is asked again for a few minutes.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tether_hub_link::creation;
use tether_hub_link::refusal::Code;
use tokio::time::{Instant, sleep};

use super::holder::{Config, Hub, Ready, log, not_got, selection};
use super::store::{Record, Store};
use crate::problem::Problem;

/// How long one status request waits for a change.
const LOOK: u64 = 5;
/// How long a hub that does not answer is asked again. It restarts within that time.
const PATIENCE: Duration = Duration::from_secs(300);
const PAUSE: Duration = Duration::from_secs(2);
/// How often one wait books again. A hub that ends every booking at once is not worth more.
const MOST_AGAIN: usize = 50;

/// What `borrow` adds to a hold.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Borrow {
    /// The longest wait in line. None waits until it is its turn, 0 takes what is there.
    pub wait_seconds: Option<u64>,
    /// Whether the hold is for one command, whose process is the bound one, and lasts as long.
    pub command: bool,
}

/// What a holder says before its device is held: to its `borrow`, and in its record.
pub(super) struct Said<'a> {
    pub ready: &'a mut Ready,
    pub store: &'a Store,
    pub record: &'a mut Record,
    last: Value,
}

impl<'a> Said<'a> {
    pub fn new(ready: &'a mut Ready, store: &'a Store, record: &'a mut Record) -> Self {
        Self {
            ready,
            store,
            record,
            last: Value::Null,
        }
    }

    /// Tells what goes on now, once for each change.
    pub fn now(&mut self, step: Value) {
        if step != self.last {
            self.ready.tell(&json!({"progress": step}));
            self.last = step;
        }
    }

    /// The hold's booking is another one from here on.
    fn booking(&mut self, id: &str) {
        self.record.booking_id = Some(id.to_owned());
        let _ = self.store.write(self.record);
    }
}

/// What a booking that waits or whose device is made says about itself.
pub(super) fn step(receipt: &Value) -> Value {
    let making = &receipt["creation"];
    if installs(receipt) {
        // Without the place in line, which says nothing about this wait and could change in it.
        let system = &receipt["download"];
        return json!({
            "stage": "installing",
            "system": {"platform": system["platform"], "version": system["version"]},
        });
    }
    match (receipt["status"].as_str(), making["stage"].as_str()) {
        (Some("preparing"), Some("booting" | "ready")) => {
            json!({"stage": "starting", "device": making["device"]})
        }
        (Some("preparing"), _) => json!({"stage": "making", "device": making["device"]}),
        _ => json!({
            "stage": "waiting",
            "place": receipt["queuePosition"],
            "code": receipt["code"],
        }),
    }
}

/// Whether the booking waits for a Mac that installs its system.
fn installs(receipt: &Value) -> bool {
    receipt["status"] == "pending" && receipt["code"] == Code::ComponentInstalling.word()
}

/// Whether a request may succeed when it is sent again: the hub, or what stands before it, was
/// not there or had no time.
fn passes(problem: &Problem) -> bool {
    problem.code().is_some_and(|code| {
        matches!(
            code,
            Code::HubUnreachable
                | Code::ConnectionLost
                | Code::HubStopping
                | Code::HubBusy
                | Code::HubUnavailable
                | Code::Unavailable
                | Code::BadGateway
                | Code::GatewayTimeout
                | Code::TooManyRequests
                | Code::Internal
        )
    })
}

/// Whose wait it is: how it asks the hub, and who hears about it.
pub(crate) trait Waiter {
    /// One booking request, as `library::booking` takes it.
    fn booking(
        &self,
        action: &'static str,
        id: &str,
        selection: Value,
    ) -> impl Future<Output = Result<Value, Problem>> + Send;
    /// What goes on now. The same step may come many times.
    fn said(&mut self, step: Value);
    /// The wait goes on with this booking instead of the one before.
    fn booked(&mut self, id: &str);
    /// Why the booking is over without its device.
    fn over(&self, receipt: &Value) -> Problem;
}

/// The wait of a holder. `config` then has the booking that got the device.
struct Holding<'a, 'b> {
    config: &'a mut Config,
    hub: &'a Hub,
    said: &'a mut Said<'b>,
}

impl Waiter for Holding<'_, '_> {
    async fn booking(
        &self,
        action: &'static str,
        id: &str,
        selection: Value,
    ) -> Result<Value, Problem> {
        if action == "create" {
            log("booking");
        }
        self.hub.booking(action, id, selection).await
    }

    fn said(&mut self, step: Value) {
        self.said.now(step);
    }

    fn booked(&mut self, id: &str) {
        self.said.booking(id);
        self.config.booking_id = Some(id.to_owned());
    }

    fn over(&self, receipt: &Value) -> Problem {
        not_got(self.config, receipt)
    }
}

/// Waits for the device `config` asks for.
pub(super) async fn wait(
    config: &mut Config,
    borrow: &Borrow,
    hub: &Hub,
    said: &mut Said<'_>,
) -> Result<(Value, bool), Problem> {
    let asked = selection(config);
    let id = config.booking_id.clone().unwrap_or_default();
    let mut holding = Holding { config, hub, said };
    stand(asked, id, borrow.wait_seconds, &mut holding).await
}

/// Sends the request of the booking `id`, and looks it up when the reply was lost.
async fn book(waiter: &impl Waiter, id: &str, asked: &Value) -> Result<Value, Problem> {
    match waiter.booking("create", id, asked.clone()).await {
        Ok(receipt) => Ok(receipt),
        Err(error) => match waiter.booking("status", id, Value::Null).await {
            Ok(receipt) => Ok(receipt),
            Err(_) => Err(error),
        },
    }
}

/// Makes the booking `id` of what `asked` says and waits until it, or the one that took its
/// place, has a device: for `wait` seconds in line at most, 0 for what is there now, None until
/// it is its turn. The flag says that the hub had no use for the metadata.
pub(crate) async fn stand(
    mut asked: Value,
    mut id: String,
    wait: Option<u64>,
    waiter: &mut (impl Waiter + Send + Sync),
) -> Result<(Value, bool), Problem> {
    match wait {
        Some(0) => asked["waitSeconds"] = json!(0),
        _ => asked["untilMyTurn"] = json!(true),
    }
    let started = Instant::now();
    let deadline = wait.map(|seconds| started + Duration::from_secs(seconds));
    let mut silent: Option<Instant> = None;
    // A hub that cannot be reached at first is not waited for: the origin may be wrong.
    let mut known = false;
    for _ in 0..MOST_AGAIN {
        let mut receipt = loop {
            match book(waiter, &id, &asked).await {
                Ok(receipt) => break receipt,
                Err(problem) if known && patient(&mut silent, &problem) => sleep(PAUSE).await,
                Err(problem) => return Err(problem),
            }
        };
        known = true;
        let ignored = receipt["metadata"] == tether_hub_link::metadata::IGNORED;
        let mut made_by: Option<Instant> = None;
        // The booking to name when booking again, or None when its place in line is lost.
        let earlier = loop {
            silent = None;
            match receipt["status"].as_str() {
                Some("reserved") => return Ok((receipt, ignored)),
                Some("pending" | "preparing") => {}
                Some("interrupted") => break Some(id.clone()),
                Some("expired") if receipt["code"] == Code::ClientGone.word() => break None,
                _ => return Err(waiter.over(&receipt)),
            }
            waiter.said(step(&receipt));
            // The caller's wait is for the line. A Mac that makes the device has its own limit.
            match creation::time_left(&receipt) {
                Some(left) => {
                    let end = *made_by.get_or_insert_with(|| Instant::now() + left);
                    if Instant::now() >= end {
                        let code = Code::CreateTimedOut;
                        return Err(Problem::new(code, code.meaning()));
                    }
                }
                None => made_by = None,
            }
            let left = deadline.filter(|_| made_by.is_none()).map(|end| {
                // A booking that takes what is there is answered at once, or a little later when
                // the Mac is asked first.
                let end = if wait == Some(0) {
                    end + Duration::from_secs(30)
                } else {
                    end
                };
                end.saturating_duration_since(Instant::now())
            });
            if left.is_some_and(|left| left.is_zero()) {
                let why = match installs(&receipt) {
                    true => super::holder::NOT_INSTALLED_YET,
                    false => "No device was free in time.",
                };
                return Err(Problem::new(Code::QueueExpired, why));
            }
            let look = left.map_or(LOOK, |left| left.as_secs().clamp(1, LOOK));
            receipt = loop {
                match waiter
                    .booking("status", &id, json!({"waitSeconds": look}))
                    .await
                {
                    Ok(receipt) => break receipt,
                    // The hub is back and does not know the booking: it kept nothing of it.
                    Err(problem) if problem.status == Some(404) => {
                        break json!({"status": "interrupted"});
                    }
                    Err(problem) if patient(&mut silent, &problem) => {
                        waiter.said(json!({"stage": "unreachable"}));
                        sleep(PAUSE).await;
                    }
                    Err(problem) => return Err(problem),
                }
            };
        };
        // The new booking is not made in the same moment again and again.
        sleep(PAUSE).await;
        id = crate::library::booking_id();
        waiter.said(json!({"stage": "again", "keptPlace": earlier.is_some()}));
        waiter.booked(&id);
        match earlier {
            Some(earlier) if wait != Some(0) => asked["follows"] = json!(earlier),
            // At the end of the line, as anybody who comes now.
            _ => {
                if let Some(fields) = asked.as_object_mut() {
                    fields.remove("follows");
                }
            }
        }
    }
    Err(Problem::new(
        Code::Interrupted,
        "The hub ended the booking again and again. Try again later.",
    ))
}

/// Whether to go on after `problem`: it passes, and the hub was not silent for too long.
fn patient(silent: &mut Option<Instant>, problem: &Problem) -> bool {
    passes(problem) && silent.get_or_insert_with(Instant::now).elapsed() < PATIENCE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_stage_of_a_booking_is_told_with_what_there_is_to_know() {
        let device = json!({"model": "iPhone 17 Pro", "platform": "iOS", "osVersion": "27.1"});
        assert_eq!(
            step(&json!({"status": "pending", "queuePosition": 3, "code": "running_limit"})),
            json!({"stage": "waiting", "place": 3, "code": "running_limit"})
        );
        for (stage, told) in [
            ("asked", "making"),
            ("creating", "making"),
            ("booting", "starting"),
            ("ready", "starting"),
            ("a_later_word", "making"),
        ] {
            let receipt = json!({"status": "preparing",
                "creation": {"stage": stage, "ms": 1200, "device": device}});
            // Without the time that passed, which would make every look a change.
            assert_eq!(step(&receipt), json!({"stage": told, "device": device}));
        }
    }

    #[test]
    fn an_installation_is_one_step_whatever_the_line_does_meanwhile() {
        let receipt = |place: u64, state: &str| {
            json!({"status": "pending", "queuePosition": place, "code": "component_installing",
                "download": {"platform": "ios", "version": "27.1", "state": state}})
        };
        let told = json!({"stage": "installing", "system": {"platform": "ios", "version": "27.1"}});
        assert_eq!(step(&receipt(2, "installing")), told);
        assert_eq!(step(&receipt(1, "installed")), told);
    }

    #[test]
    fn only_a_hub_that_is_not_there_is_asked_again() {
        let mut silent = None;
        for code in [
            Code::HubUnreachable,
            Code::HubStopping,
            Code::BadGateway,
            Code::Unavailable,
        ] {
            assert!(patient(&mut silent, &Problem::new(code, "")), "{code:?}");
        }
        for code in [Code::TokenRevoked, Code::Requirements, Code::UnknownModel] {
            assert!(!patient(&mut silent, &Problem::new(code, "")), "{code:?}");
        }
        let long_ago = Instant::now().checked_sub(PATIENCE);
        if let Some(mut silent) = long_ago.map(Some) {
            let problem = Problem::new(Code::HubUnreachable, "");
            assert!(!patient(&mut silent, &problem));
        }
    }
}
