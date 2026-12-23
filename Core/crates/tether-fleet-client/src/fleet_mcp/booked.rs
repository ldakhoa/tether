//! `connect_device` for a request the hub has to book first: the hub chooses the device, starts it
//! in a service tier, or shows a label with it. The booking is made, waited for and attached in
//! one call, so an agent sees one tool that holds a device.

use std::sync::Arc;

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use tether_hub_link::choice::{self, Candidate, Match};
use tether_hub_link::dial::LONGEST_WAIT_SECONDS;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::Fleet;
use super::devices::{Devices, coded, valid_session};
use crate::caller::{self, Run};
use crate::choosing;
use crate::http_client::HttpClient;
use crate::problem::Problem;

/// The length to ask for on a hub that does not say how long a booking may be.
const USUAL_CEILING: u64 = 3600;

/// Whether `arguments` ask for something only a booking has, or name a booking without its device.
pub(super) fn needed(arguments: &Map<String, Value>) -> bool {
    ["match", "serviceTier", "label", "retention"]
        .iter()
        .any(|field| arguments.contains_key(*field))
        || arguments.contains_key("bookingId") && !arguments.contains_key("sessionId")
}

/// What the hub is asked, and what stays for the attach.
struct Plan {
    booking: String,
    /// None to attach a booking that exists.
    selection: Option<Value>,
    /// None leaves the wait to the hub.
    wait: Option<u64>,
    /// `typing`, `capture` and `preloadBuildId`.
    rest: Map<String, Value>,
}

fn plan(mut arguments: Map<String, Value>, physical: bool) -> Result<Plan, &'static str> {
    const FIELDS: &str = "Check the fields of connect_device.";
    if arguments.contains_key("reset") {
        return Err("reset needs a device that is held already.");
    }
    if let Some(booking) = arguments.remove("bookingId") {
        let id = booking
            .as_str()
            .filter(|id| tether_hub_link::dial::booking_timestamp(id).is_some())
            .ok_or("Check the bookingId.")?;
        let known = ["typing", "capture", "preloadBuildId"];
        if arguments.keys().any(|key| !known.contains(&key.as_str())) {
            return Err("A bookingId fixes the device and how it is held. Leave out the rest.");
        }
        return Ok(Plan {
            booking: id.to_owned(),
            selection: None,
            wait: Some(LONGEST_WAIT_SECONDS),
            rest: arguments,
        });
    }
    let wait = match arguments.remove("waitSeconds") {
        None => None,
        Some(wait) => Some(
            wait.as_u64()
                .filter(|seconds| *seconds <= LONGEST_WAIT_SECONDS)
                .ok_or("waitSeconds takes 0 to 3600.")?,
        ),
    };
    let mut selection = match arguments.remove("match") {
        Some(mut wanted) => {
            if physical {
                // This server claims real phones only, so a caller need not say so.
                let fields = wanted.as_object_mut().ok_or(FIELDS)?;
                fields.insert("kind".into(), json!(choice::REAL_DEVICE));
            }
            let wanted: Match = serde_json::from_value(wanted).map_err(|_| FIELDS)?;
            if wanted.read()?.real && !physical {
                return Err("This server claims virtual devices only.");
            }
            json!({"match": wanted})
        }
        None if physical => {
            return Err("A lab phone has no service tier, and takes a label only with match.");
        }
        None => {
            let id = |value: Option<Value>| {
                value
                    .and_then(|id| id.as_str().map(str::to_owned))
                    .filter(|id| valid_session(id))
                    .ok_or("Give match, or sessionId with its revision from list_devices.")
            };
            let first = Candidate {
                session_id: id(arguments.remove("sessionId"))?,
                revision: id(arguments.remove("revision"))?,
            };
            match arguments.remove("alternatives") {
                None => json!(first),
                Some(others) => {
                    // The hub takes a booted device first anyway.
                    if arguments.remove("routing").is_some_and(|way| way != "warm") {
                        return Err(
                            "With serviceTier or label the hub takes a booted device first. Leave out routing list.",
                        );
                    }
                    let mut list = vec![first];
                    list.extend(
                        serde_json::from_value::<Vec<Candidate>>(others).map_err(|_| FIELDS)?,
                    );
                    if !choice::valid_candidates(&list) {
                        return Err("Give each of the alternatives once, 15 devices at most.");
                    }
                    json!({"candidates": list})
                }
            }
        }
    };
    if let Some(wait) = wait {
        selection["waitSeconds"] = json!(wait);
    }
    if let Some(tier) = arguments.remove("serviceTier") {
        if physical {
            return Err("A lab phone has no service tier.");
        }
        tether_hub_link::agent::services::ServiceTier::asked(&tier)?;
        selection["serviceTier"] = tier;
    }
    if let Some(label) = arguments.remove("label") {
        if !label.as_str().is_some_and(choice::valid_label) {
            return Err(choice::LABEL_RULE);
        }
        selection["label"] = label;
    }
    if let Some(retention) = arguments.remove("retention") {
        if physical {
            return Err("A lab phone is kept, so it has no retention.");
        }
        if retention != choice::KEEP_NOTHING {
            return Err(choice::RETENTION_RULE);
        }
        selection["retention"] = retention;
    }
    if let Some(pairs) = arguments.remove("metadata") {
        let pairs = tether_hub_link::metadata::check(&pairs).map_err(|_| FIELDS)?;
        if !pairs.is_empty() {
            selection["metadata"] = json!(pairs);
        }
    }
    if arguments
        .keys()
        .any(|key| !["typing", "capture", "preloadBuildId"].contains(&key.as_str()))
    {
        return Err("Use match, or sessionId with its revision and alternatives, not both.");
    }
    Ok(Plan {
        booking: crate::library::booking_id(),
        selection: Some(selection),
        wait,
        rest: arguments,
    })
}

/// Makes the booking and waits until its device is there.
fn reserve(
    client: &HttpClient,
    id: &str,
    selection: Option<Value>,
    wait: Option<u64>,
    run: Option<Run>,
    cancel: &CancellationToken,
) -> Result<Value, Problem> {
    let selection = match selection {
        None => None,
        Some(mut selection) => {
            let known = crate::library::token_status(client);
            let status = match known {
                Ok(status) if choosing::names(&status, choosing::BY_MATCH) => status,
                Err(problem) if !problem.is(Code::HubTooOld) => return Err(problem),
                _ => {
                    return Err(choosing::too_old("match, serviceTier, retention and label"));
                }
            };
            if selection.get("retention").is_some()
                && !choosing::names(&status, choosing::KEEPS_NOTHING)
            {
                return Err(choosing::too_old("retention"));
            }
            if let Some((_, field)) = choosing::unknown_to(&status, &selection["match"]) {
                return Err(choosing::too_old(field));
            }
            // As long as the hub allows, as a hold without a booking: an idle one ends sooner.
            selection["leaseSeconds"] = json!(choosing::ceiling(&status).unwrap_or(USUAL_CEILING));
            if let Some(run) = caller::run_to_book(client, run)? {
                selection["runId"] = json!(run);
            }
            Some(selection)
        }
    };
    crate::library::reserve(client, id, selection, wait, &|| cancel.is_cancelled())
}

impl Fleet {
    pub(super) async fn connect_booked(
        &self,
        devices: &Devices,
        arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        let Plan {
            booking,
            selection,
            wait,
            rest,
        } = plan(arguments, self.physical)
            .map_err(|message| McpError::invalid_params(message, None))?;
        if devices.shares_live()
            && (selection.as_ref()).is_some_and(|asked| asked.get("retention").is_some())
        {
            return Err(McpError::invalid_params(
                "This server shares the live view (--share-live), which retention none rules out.",
                None,
            ));
        }
        if let Some(occupied) = devices.occupied() {
            return Ok(occupied);
        }
        let stopped = || McpError::internal_error("Fleet reader stopped.", None);
        let made_here = selection.is_some();
        let (client, id, token) = (self.client.clone(), booking.clone(), cancel.clone());
        let run = self.run.clone();
        let reserved = tokio::task::spawn_blocking(move || {
            reserve(&client, &id, selection, wait, run, &token)
        })
        .await
        .map_err(|_| stopped())?;
        let receipt = match reserved {
            Ok(receipt) => receipt,
            Err(problem) => return Ok(coded(problem.message(), &problem.refusal)),
        };
        if !receipt["sessionId"].as_str().is_some_and(valid_session) {
            return Ok(coded(
                "This hub does not say which device a booking has. Pass its sessionId and revision too.",
                &Code::HubTooOld.into(),
            ));
        }
        let mut attach = rest;
        for key in ["sessionId", "revision"] {
            attach.insert(key.into(), receipt[key].clone());
        }
        attach.insert("bookingId".into(), json!(booking));
        let tier = receipt["serviceTier"]["asked"].is_object();
        if tier {
            attach.insert(
                "serviceTier".into(),
                receipt["serviceTier"]["asked"].clone(),
            );
        }
        let result = devices.call("connect_device", attach, cancel).await;
        let held = matches!(&result, Ok(result) if result.is_error != Some(true));
        let client = self.client.clone();
        if !held {
            if made_here {
                cancel_booking(client, booking).await;
            }
            return result;
        }
        // The idle and start limits of this Mac, which a caller that listed nothing lacks.
        if let Ok(Ok(page)) = tokio::task::spawn_blocking(move || {
            crate::library::list(&client, "devices", &Map::new())
        })
        .await
        {
            devices.note_idle_limits(&page.to_string());
        }
        result.map(|result| described(result, devices, &booking, &receipt, tier))
    }
}

async fn cancel_booking(client: Arc<HttpClient>, id: String) {
    let _ = tokio::task::spawn_blocking(move || {
        crate::library::booking(&client, "cancel", &id, Value::Null)
    })
    .await;
}

/// Adds what the booking says to the answer of the attach.
fn described(
    mut result: CallToolResult,
    devices: &Devices,
    booking: &str,
    receipt: &Value,
    tier: bool,
) -> CallToolResult {
    let ready = result
        .content
        .first()
        .and_then(|block| block.as_text())
        .and_then(|text| serde_json::from_str::<Value>(&text.text).ok());
    let Some(mut ready) = ready.filter(Value::is_object) else {
        return result;
    };
    if let Some(id) = ready["sessionId"].as_str() {
        ready["idleTimeoutSeconds"] = json!(devices.idle_limit(id));
    }
    ready["bookingId"] = json!(booking);
    ready["device"] = receipt["device"].clone();
    if tier {
        ready["serviceTier"] = receipt["serviceTier"].clone();
        ready["next"] = json!(
            "Call boot_device: it starts the device in the service tier you asked for, and restarts one that runs in another."
        );
    }
    result.content[0] = ContentBlock::text(ready.to_string());
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: Value, physical: bool) -> Result<(Option<Value>, Value), &'static str> {
        let arguments = arguments.as_object().unwrap().clone();
        assert!(needed(&arguments), "{arguments:?}");
        plan(arguments, physical).map(|plan| (plan.selection, Value::Object(plan.rest)))
    }

    #[test]
    fn a_plain_connect_needs_no_booking() {
        let id = "a".repeat(43);
        for plain in [
            json!({"sessionId": id}),
            json!({"sessionId": id, "revision": id, "bookingId": "x"}),
            json!({"sessionId": id, "revision": id, "waitSeconds": 5, "typing": "keys"}),
        ] {
            assert!(!needed(plain.as_object().unwrap()), "{plain}");
        }
    }

    #[test]
    fn one_call_becomes_one_booking_and_the_rest_waits_for_the_attach() {
        let (a, b, r) = ("a".repeat(43), "b".repeat(43), "r".repeat(43));
        let (asked, rest) = read(
            json!({"match":{"platform":"ios","pool":"mobile"},"label":"Checkout",
                "serviceTier":{"name":"lean","except":["push"]},"retention":"none","waitSeconds":9,"capture":true}),
            false,
        )
        .unwrap();
        assert_eq!(
            asked.unwrap(),
            json!({"match":{"platform":"ios","pool":"mobile"},"label":"Checkout",
                "serviceTier":{"name":"lean","except":["push"]},"retention":"none","waitSeconds":9})
        );
        assert_eq!(rest, json!({"capture":true}));
        let (asked, _) = read(json!({"sessionId":a,"revision":r,"label":"One"}), false).unwrap();
        assert_eq!(
            asked.unwrap(),
            json!({"sessionId":a,"revision":r,"label":"One"})
        );
        let (asked, _) = read(
            json!({"sessionId":a,"revision":r,"label":"Two",
                "alternatives":[{"sessionId":b,"revision":r}],"routing":"warm"}),
            false,
        )
        .unwrap();
        assert_eq!(asked.unwrap()["candidates"][1]["sessionId"], b);
        // Zero never waits; without waitSeconds the hub's own wait applies.
        let (asked, _) = read(json!({"match":{},"waitSeconds":0}), false).unwrap();
        assert_eq!(asked.unwrap(), json!({"match":{},"waitSeconds":0}));
        let made = json!({"match":{"platform":"ios","create":true}});
        let (asked, _) = read(made.clone(), false).unwrap();
        assert_eq!(asked.unwrap(), made);
        // An existing booking is only looked up.
        let id = crate::library::booking_id();
        let (asked, rest) = read(json!({"bookingId":id,"preloadBuildId":7}), false).unwrap();
        assert_eq!((asked, rest), (None, json!({"preloadBuildId":7})));
    }

    #[test]
    fn only_a_server_for_real_phones_asks_for_one() {
        assert!(read(json!({"match":{"kind":"device"}}), false).is_err());
        let (asked, _) = read(json!({"match":{"platform":"ios"}}), true).unwrap();
        assert_eq!(asked.unwrap()["match"]["kind"], "device");
        // Whatever the caller names, this server never takes a virtual one.
        let (asked, _) = read(json!({"match":{"kind":"simulator"}}), true).unwrap();
        assert_eq!(asked.unwrap()["match"]["kind"], "device");
        assert!(read(json!({"match":{},"serviceTier":{"name":"lean"}}), true).is_err());
        assert!(read(json!({"match":{},"retention":"none"}), true).is_err());
        assert!(read(json!({"match":{},"retention":"kept"}), false).is_err());
    }

    #[test]
    fn a_request_that_says_two_things_is_refused() {
        let (a, r) = ("a".repeat(43), "r".repeat(43));
        for bad in [
            json!({"match":{},"sessionId":a}),
            json!({"match":{},"alternatives":[]}),
            json!({"match":{"color":"red"}}),
            json!({"match":{"create":"yes"}}),
            json!({"match":{"create":true,"baseline":"shop"}}),
            json!({"match":{},"waitSeconds":3601}),
            json!({"match":{},"waitSeconds":-1}),
            json!({"label":"In order","sessionId":a,"revision":r,"routing":"list",
                "alternatives":[{"sessionId":"b".repeat(43),"revision":r}]}),
            json!({"match":{},"reset":true}),
            json!({"match":{},"label":"a\nb"}),
            json!({"match":{},"serviceTier":{"name":"lean","keep":[],"except":[]}}),
            json!({"label":"No device"}),
            json!({"label":"No revision","sessionId":a}),
            json!({"label":"Twice","sessionId":a,"revision":r,
                "alternatives":[{"sessionId":a,"revision":r}]}),
            json!({"bookingId":"17"}),
            json!({"bookingId":crate::library::booking_id(),"label":"Late"}),
        ] {
            assert!(read(bad.clone(), false).is_err(), "{bad}");
        }
    }
}
