//! A device reset: another disposable simulator or emulator like the one held, for the next replay
//! of a flow.
//!
//! A disposable device is new for each hold and its Mac deletes it afterwards, so nothing the last
//! replay left behind, in any app or setting, reaches the next one. The hub is asked for one with a
//! booking, as `connect_device` with `match` asks: it chooses the device, and its limits, pools and
//! admission rules apply as to any other. The held device is let go by the caller, and only once
//! the new one is ready.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::baseline::report::Summary;
use tether_hub_link::choice::{KEEP_NOTHING, Match, Wanted};
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use crate::caller::Run;
use crate::fleet_mcp::booked;
use crate::fleet_mcp::devices::valid_session;
use crate::http_client::HttpClient;
use crate::library;
use crate::problem::Problem;

/// What the listing says of a device that is deleted after its hold.
pub(crate) const DISPOSABLE: &str = "single_use";

pub(crate) const KEPT: &str = "A device reset needs a disposable simulator or emulator (capability single_use), which is new for each hold. The held device is one that stays, so it was not replaced. Hold a disposable one, or use the app reset.";
pub(crate) const NONE_FREE: &str = "No other disposable device like the held one is free, so the held one was not replaced. Wait until its pool has another one, or use the app reset.";
const UNLISTED: &str = "The hub does not list the held device any more, so it was not replaced. List the devices and connect again.";
const UNDESCRIBED: &str =
    "The hub does not say enough about the held device to ask for another one like it.";

/// The usual and the longest pause between two looks at the hub's list. The pause grows after the hub
/// refused a booking, because every refused one counts toward the account's hourly quota, and
/// shrinks again with each look that led to none.
const PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

/// What the caller asks of the new device, beside being like the one it holds.
#[derive(Clone, Default)]
pub(crate) struct Asked {
    /// The features and tags the first device was chosen by, as the caller wrote them.
    pub capabilities: Option<String>,
    pub tags: Option<String>,
    pub tier: Option<ServiceTier>,
    /// Whether the held device was booked with retention `none`, which then goes for the new one.
    pub keep_nothing: bool,
    /// The pairs for the hub's admission program.
    pub metadata: Map<String, Value>,
    pub run: Option<Run>,
    /// How long to look for a free one. Zero looks once.
    pub wait: Duration,
}

/// A device that is reserved for this caller for a few seconds, to be attached with its booking.
pub(crate) struct Fresh {
    pub booking: String,
    pub id: String,
    pub revision: String,
    /// The device in the hub's list.
    pub row: Value,
}

fn disposable(row: &Value) -> bool {
    row["capabilities"]
        .as_array()
        .is_some_and(|names| names.iter().any(|name| name == DISPOSABLE))
}

/// What a device of the same pool as `row` is: the same model and system, made from the same
/// baseline or image, on a Mac of the same group, and disposable.
fn like(row: &Value, asked: &Asked) -> Result<Match, Problem> {
    if !disposable(row) {
        return Err(Problem::new(Code::Requirements, KEPT));
    }
    let text = |key: &str| {
        row[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let names = |list: &Option<String>| {
        (list.iter().flat_map(|list| list.split(',')))
            .map(|name| name.trim().to_owned())
            .collect::<Vec<_>>()
    };
    let mut capabilities = names(&asked.capabilities);
    if !capabilities.iter().any(|name| name == DISPOSABLE) {
        capabilities.push(DISPOSABLE.into());
    }
    let mut tags: Vec<_> = (names(&asked.tags).iter())
        .map(|tag| format!("tag={tag}"))
        .collect();
    tags.sort();
    tags.dedup();
    let baseline = serde_json::from_value::<Summary>(row["baseline"].clone())
        .ok()
        .map(|baseline| baseline.id());
    Ok(Match {
        platform: match row["platform"].as_str() {
            Some("iOS" | "iPadOS") => Some("ios".into()),
            Some("Android" | "android") => Some("android".into()),
            _ => None,
        },
        kind: text("kind"),
        model: text("model"),
        os_version: text("osVersion"),
        capabilities: Some(capabilities.join(",")),
        require: (!tags.is_empty()).then(|| tags.join(",")),
        image: text("workerImage").filter(|_| baseline.is_none()),
        baseline,
        pool: row["pools"][0].as_str().map(str::to_owned),
        ..Match::default()
    })
}

/// Whether the hub could give `row` for `wanted` now, as far as its list says.
fn free(row: &Value, held: &str, wanted: &Match, read: &Wanted) -> bool {
    row["sessionId"] != held
        && row["busy"] != true
        && (wanted.image.as_deref()).is_none_or(|image| row["workerImage"] == image)
        && read.matches(row)
}

/// Whether `problem` says that this moment has no such device, and another one may.
fn may_pass(problem: &Problem) -> bool {
    matches!(
        problem.code(),
        Some(
            Code::DeviceBusy
                | Code::QueueExpired
                | Code::Requirements
                | Code::Unreported
                | Code::NoSuchDevice
                | Code::HostOffline
                | Code::HostPressure
                | Code::LoadUnknown
                | Code::IosLimit
                | Code::AndroidLimit
                | Code::RunningLimit
                | Code::AgentLimit
        )
    )
}

/// How long to wait before the next look, after a pause of `pause`.
fn next_pause(pause: Duration, refused: bool) -> Duration {
    if refused {
        (pause * 2).min(LONGEST_PAUSE)
    } else {
        (pause / 2).max(PAUSE)
    }
}

/// Whether `problem` says that the hub could not be asked at this moment, as while it restarts.
fn out_of_reach(problem: &Problem) -> bool {
    match problem.status {
        Some(status) => matches!(status, 502..=504),
        None => matches!(
            problem.code(),
            Some(Code::HubUnreachable | Code::ConnectionLost)
        ),
    }
}

fn rows(client: &HttpClient) -> Result<Vec<Value>, Problem> {
    let mut page = library::page(client, "/api/v1/devices")?;
    match page["items"].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err(Problem::new(Code::NoSuchDevice, UNLISTED)),
    }
}

fn cancelled() -> Problem {
    Problem::new(
        Code::Cancelled,
        "Cancelled. The held device was not changed.",
    )
}

/// Reserves another disposable device like `held`. Nothing happens to `held`.
///
/// Another one is booked only while the list shows a free one, so a long wait does not fill the
/// hub's list of bookings with refused ones. The first look has to succeed. A later one that does
/// not reach the hub is made again until the time is up.
pub(crate) fn reserve(
    client: &HttpClient,
    held: &str,
    asked: &Asked,
    cancel: &CancellationToken,
) -> Result<Fresh, Problem> {
    let deadline = Instant::now() + asked.wait;
    let mut pause = PAUSE;
    let mut listed = rows(client)?;
    let mut unasked = None;
    let row = (listed.iter().find(|row| row["sessionId"] == held))
        .ok_or_else(|| Problem::new(Code::NoSuchDevice, UNLISTED))?;
    let wanted = like(row, asked)?;
    let read = wanted
        .read()
        .map_err(|_| Problem::new(Code::Unreported, UNDESCRIBED))?;
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let mut refused = false;
        if listed.iter().any(|row| free(row, held, &wanted, &read)) {
            match book(client, &wanted, asked, cancel) {
                Err(problem) if may_pass(&problem) => refused = true,
                result => return result,
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(unasked.unwrap_or_else(|| Problem::new(Code::DeviceBusy, NONE_FREE)));
        }
        pause = next_pause(pause, refused);
        sleep(pause.min(left), cancel);
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        (listed, unasked) = match rows(client) {
            Ok(rows) => (rows, None),
            Err(problem) if out_of_reach(&problem) => (Vec::new(), Some(problem)),
            Err(problem) => return Err(problem),
        };
    }
}

fn selection(wanted: &Match, asked: &Asked) -> Value {
    let mut selection = json!({"match": wanted, "waitSeconds": 0});
    if let Some(tier) = &asked.tier {
        selection["serviceTier"] = crate::choosing::asked_tier(tier);
    }
    if asked.keep_nothing {
        selection["retention"] = json!(KEEP_NOTHING);
    }
    if !asked.metadata.is_empty() {
        selection["metadata"] = json!(asked.metadata);
    }
    selection
}

/// One booking that does not wait in a queue: the hub gives the device now or not at all.
fn book(
    client: &HttpClient,
    wanted: &Match,
    asked: &Asked,
    cancel: &CancellationToken,
) -> Result<Fresh, Problem> {
    let booking = library::booking_id();
    let selection = selection(wanted, asked);
    let run = asked.run.clone();
    let receipt = booked::reserve(client, &booking, Some(selection), Some(0), run, cancel)?;
    let name = |key: &str| {
        receipt[key]
            .as_str()
            .filter(|name| valid_session(name))
            .map(str::to_owned)
    };
    let Some((id, revision)) = name("sessionId").zip(name("revision")) else {
        cancel_booking(client, &booking);
        return Err(Problem::new(
            Code::HubTooOld,
            "This hub does not say which device a booking has. Update the hub.",
        ));
    };
    let row = rows(client).map(|rows| rows.into_iter().find(|row| row["sessionId"] == id));
    match row {
        // The hub was asked for one, and what it gave is checked all the same.
        Ok(Some(row)) if disposable(&row) => Ok(Fresh {
            booking,
            id,
            revision,
            row,
        }),
        answer => {
            cancel_booking(client, &booking);
            Err(answer
                .err()
                .unwrap_or_else(|| Problem::new(Code::NoSuchDevice, NONE_FREE)))
        }
    }
}

/// Lets go of a booking that was not attached. One that was ends with its connection.
pub(crate) fn cancel_booking(client: &HttpClient, id: &str) {
    let _ = library::booking(client, "cancel", id, Value::Null);
}

fn sleep(time: Duration, cancel: &CancellationToken) {
    let until = Instant::now() + time;
    while !cancel.is_cancelled() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(letter: &str) -> Value {
        json!({"sessionId": letter.repeat(43), "revision": letter.repeat(43), "platform": "iOS",
            "kind": "simulator", "model": "iPhone 17", "osVersion": "26.5", "busy": false,
            "state": "booted", "capabilities": ["agents_only", "single_use"], "pools": ["nightly"],
            "workerImage": "phone-26", "tags": ["ci"]})
    }

    #[test]
    fn another_device_is_of_the_same_pool_and_disposable() {
        let mut held = row("A");
        let asked = Asked {
            capabilities: Some("agents_only".into()),
            tags: Some("ci, gpu".into()),
            ..Asked::default()
        };
        assert_eq!(
            json!(like(&held, &asked).unwrap()),
            json!({"platform": "ios", "kind": "simulator", "model": "iPhone 17",
                "osVersion": "26.5", "capabilities": "agents_only,single_use",
                "require": "tag=ci,tag=gpu", "image": "phone-26", "pool": "nightly"})
        );
        // The version of a baseline says more than the image it was made from.
        held["baseline"] = json!({"name": "signed-in", "version": 3, "kind": "image",
            "platform": "ios", "digest": "0".repeat(64)});
        let wanted = json!(like(&held, &Asked::default()).unwrap());
        assert_eq!(wanted["baseline"], "signed-in@3");
        assert_eq!(wanted["capabilities"], "single_use");
        assert!(wanted.get("image").is_none() && wanted.get("require").is_none());
        let bare = json!({"platform": "Android", "kind": "emulator",
            "capabilities": ["single_use"], "model": null, "osVersion": "15"});
        assert_eq!(
            json!(like(&bare, &Asked::default()).unwrap()),
            json!({"platform": "android", "kind": "emulator", "osVersion": "15",
                "capabilities": "single_use"})
        );
    }

    #[test]
    fn a_device_that_stays_has_no_device_reset() {
        for capabilities in [json!(null), json!([]), json!(["agents_only"])] {
            let mut held = row("A");
            held["capabilities"] = capabilities;
            let problem = like(&held, &Asked::default()).unwrap_err();
            assert_eq!(problem.message(), KEPT);
        }
    }

    #[test]
    fn only_a_free_device_like_the_held_one_is_booked() {
        let held = row("A");
        let wanted = like(&held, &Asked::default()).unwrap();
        let read = wanted.read().unwrap();
        let fits = |row: &Value| free(row, held["sessionId"].as_str().unwrap(), &wanted, &read);
        assert!(fits(&row("B")));
        assert!(!fits(&held));
        for (field, other) in [
            ("busy", json!(true)),
            ("model", json!("iPhone Air")),
            ("osVersion", json!("26.4")),
            ("capabilities", json!(["agents_only"])),
            ("workerImage", json!("phone-25")),
            ("pools", json!(["other"])),
        ] {
            let mut different = row("B");
            different[field] = other;
            assert!(!fits(&different), "{field}");
        }
    }

    #[test]
    fn the_pause_grows_after_a_refusal_and_shrinks_step_by_step() {
        assert_eq!(next_pause(PAUSE, false), PAUSE);
        let mut pause = PAUSE;
        for seconds in [4, 8, 15, 15] {
            pause = next_pause(pause, true);
            assert_eq!(pause, Duration::from_secs(seconds));
        }
        for millis in [7500, 3750, 2000, 2000] {
            pause = next_pause(pause, false);
            assert_eq!(pause, Duration::from_millis(millis));
        }
    }

    /// A hub on loopback that gives each request the next of `answers`: a status and a body.
    fn hub(answers: Vec<(&'static str, String)>) -> (HttpClient, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (status, body) in answers {
                let mut reader = BufReader::new(listener.accept().unwrap().0);
                let mut line = String::new();
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                }
                let length = body.len();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        (client, server)
    }

    #[test]
    fn a_look_that_does_not_reach_the_hub_does_not_end_the_wait() {
        let held = row("A");
        let id = held["sessionId"].as_str().unwrap();
        let list = || ("200 OK", json!({"items": [held]}).to_string());
        let down = || ("503 Service Unavailable", String::new());
        let refused = || ("401 Unauthorized", String::new());
        let wait = |answers, millis| {
            let (client, server) = hub(answers);
            let asked = Asked {
                wait: Duration::from_millis(millis),
                ..Asked::default()
            };
            let problem = reserve(&client, id, &asked, &CancellationToken::new())
                .err()
                .unwrap();
            server.join().unwrap();
            problem
        };
        // The look after the failed one finds the hub again, and still no free device.
        assert_eq!(
            wait(vec![list(), down(), list()], 3000).message(),
            NONE_FREE
        );
        // The last look says why nothing was found.
        assert_eq!(wait(vec![list(), down()], 100).status, Some(503));
        // The first look, and a refusal, end the wait at once.
        assert_eq!(wait(vec![down()], 60_000).status, Some(503));
        assert_eq!(wait(vec![list(), refused()], 100).status, Some(401));
    }

    #[test]
    fn the_new_device_is_booked_with_what_the_first_one_was() {
        let wanted = like(&row("A"), &Asked::default()).unwrap();
        let plain = selection(&wanted, &Asked::default());
        assert_eq!(plain, json!({"match": wanted, "waitSeconds": 0}));
        let asked = Asked {
            tier: Some(ServiceTier::new("lean", Vec::new()).unwrap()),
            keep_nothing: true,
            ..Asked::default()
        };
        let told = selection(&wanted, &asked);
        assert_eq!(told["serviceTier"]["name"], "lean");
        assert_eq!(told["retention"], "none");
    }

    #[test]
    fn a_limit_of_the_caller_is_said_at_once() {
        assert!(may_pass(&Problem::new(Code::DeviceBusy, "")));
        for code in [Code::Forbidden, Code::HubUnreachable, Code::Cancelled] {
            assert!(!may_pass(&Problem::new(code, "")));
        }
    }
}
