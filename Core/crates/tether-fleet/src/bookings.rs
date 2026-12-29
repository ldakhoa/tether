//! `tether-fleet bookings`: ask for a device, follow the request and give it to somebody else,
//! without holding the device here. `device connect` does the holding.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_fleet_client::caller;
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::problem::Problem;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::{Opt, Parsed};
use tether_fleet_client::{choosing, flow, library};
use tether_hub_link::choice;
use tether_hub_link::creation;
use tether_hub_link::device_filter::Requirements;
use tether_hub_link::dial::LONGEST_WAIT_SECONDS;
use tether_hub_link::lease::Feature;
use tether_hub_link::refusal::Code;

/// The longest booking any hub accepts, 12 hours; each hub's own limit is lower or equal and is
/// the one that refuses.
const LONGEST_SECONDS: u64 = 12 * 3600;
const USAGE: &str = "Check bookings --help.";

/// The options, beside `--session`, `--revision` and the ones of [`choosing::OPTIONS`].
const OPTIONS: &[Opt] = &[
    flow::META,
    Opt::value(
        "run",
        "id",
        "Group by a second ID from bookings new-id for cleanup. On create, else TETHER_FLEET_RUN, or in CI one made from the service's IDs.",
    ),
    caller::NO_RUN,
    caller::AGENT_LABEL,
    Opt::flag(
        "from-ci",
        "With new-id: print the run ID made from the IDs of the CI service this runs in.",
    ),
    Opt::value(
        "lease-seconds",
        "seconds",
        "Total connection time in seconds, 1–43200. The hub allows at most its own limit. On create, leave it out for the hub's default.",
    ),
    Opt::value(
        "max-lease-seconds",
        "seconds",
        "Allow renewals up to this total, 1–43200 seconds. The hub allows at most its own limit.",
    ),
    Opt::value(
        "wait-seconds",
        "seconds",
        "On create, queue for 0–3600 seconds if the hub allows it (default: the hub's queue-wait, else 0). Wait for a status change for 1–5 seconds on status. Give up after 1–3600 seconds on wait (default: 300).",
    ),
    Opt::value(
        "require",
        "key=value,...",
        "On create, book only a device that meets these requirements, as in devices explain.",
    ),
    Opt::value(
        "since",
        "duration",
        "With stats: read this token's finished bookings from the hub's history, such as 24h or 7d.",
    ),
    Opt::value("platform", "platform", "On create: ios or android."),
    Opt::value(
        "kind",
        "kind",
        "On create: simulator, emulator, or device for a lab's real phone or tablet.",
    ),
    Opt::value(
        "preload-build",
        "id",
        "On create with --session and --revision, check this approved library build. Installation needs a separate explicit request.",
    ),
    Opt::value(
        "candidates",
        "session:revision,...",
        "On create: take the first of these 1 to 15 devices that is free, instead of one --session.",
    ),
    Opt::value(
        "service-tier",
        "stock|lean|slim",
        "On create: only a device whose Mac starts it with this service tier. It is started in it once it is held.",
    ),
    Opt::value(
        "keep",
        "features",
        "Keep features such as push,photos with --service-tier lean or slim.",
    ),
    Opt::value(
        "except",
        "features",
        "Turn off these features too with --service-tier lean or slim. Not with --keep.",
    ),
    Opt::value("label", "text", choosing::LABEL_HELP),
    choosing::RETENTION,
    choosing::BOOKING_META,
    Opt::flag(
        "any-change",
        "With wait: return at the first change of the booking, such as its place in the queue.",
    ),
    Opt::value(
        "allow",
        "files,ports,adb",
        "With handover: what the other may do beside using the device. Nothing unless you say so. adb and commands give a shell on the device.",
    ),
];

/// Every option of the command. `pin` holds `--session` and `--revision`, shared with `devices`.
pub fn options(pin: &'static [Opt]) -> impl Iterator<Item = &'static Opt> {
    OPTIONS.iter().chain(choosing::OPTIONS).chain(pin)
}

/// The options that say how to run the command, not what to book.
fn asks_for_a_device(name: &str) -> bool {
    choosing::NAMES.contains(&name)
        || matches!(
            name,
            "session"
                | "revision"
                | "preload-build"
                | "candidates"
                | "service-tier"
                | "keep"
                | "except"
                | "label"
                | "retention"
                | "booking-meta"
                | "run"
                | "no-run"
                | "agent-label"
                | "lease-seconds"
                | "max-lease-seconds"
                | "wait-seconds"
                | "meta"
        )
}

pub fn run(
    parsed: &Parsed,
    words: &[&str],
    pin: &'static [Opt],
    json: bool,
    connect: impl Fn() -> Result<HttpClient, Problem>,
) -> Result<i32, Problem> {
    let given = |option: &Opt| match option.value {
        Some(_) => parsed.value(option.long).is_some(),
        None => parsed.has(option.long),
    };
    let accepts_only =
        |allowed: &[&str]| options(pin).all(|opt| !given(opt) || allowed.contains(&opt.long));
    match words {
        ["list"] if accepts_only(&["run"]) => {
            print_json(&library::active_bookings(&connect()?, parsed.value("run"))?);
            return Ok(exit::OK);
        }
        ["stats"] if accepts_only(&["since"]) => {
            let client = connect()?;
            print_json(&match parsed.value("since") {
                Some(since) => library::booking_history(&client, since)?,
                None => library::booking_stats(&client)?,
            });
            return Ok(exit::OK);
        }
        ["new-id"] if accepts_only(&["from-ci"]) => {
            let id = match parsed.has("from-ci") {
                false => library::booking_id(),
                true => {
                    caller::from_ci()
                        .ok_or("No CI service that gives a run ID was found here.")?
                        .id
                }
            };
            if json {
                print_json(&json!({"requestId":id}));
            } else {
                println!("{id}");
            }
            return Ok(exit::OK);
        }
        _ => (),
    }
    let [action, id] = words else {
        return Err(USAGE.into());
    };
    let seconds = |name: &str, default: &str| {
        parsed
            .value(name)
            .unwrap_or(default)
            .parse::<u64>()
            .map_err(|_| format!("Check --{name}."))
    };
    // A length the hub's limit decides on: only the range any hub could accept is checked here.
    let length = |name: &str| {
        seconds(name, "").and_then(|value| {
            (1..=LONGEST_SECONDS)
                .contains(&value)
                .then_some(value)
                .ok_or_else(|| format!("--{name} takes 1 to {LONGEST_SECONDS} seconds."))
        })
    };
    let selection = match *action {
        "create" if options(pin).all(|opt| !given(opt) || asks_for_a_device(opt.long)) => {
            let (mut value, needs_new_hub) = asked(parsed)?;
            // Left out, the hub's `queue-wait` applies.
            if parsed.value("wait-seconds").is_some() {
                value["waitSeconds"] = json!(seconds("wait-seconds", "")?);
            }
            if parsed.value("lease-seconds").is_some() {
                value["leaseSeconds"] = json!(length("lease-seconds")?);
            }
            if parsed.value("max-lease-seconds").is_some() {
                value["maxLeaseSeconds"] = json!(length("max-lease-seconds")?);
            }
            let metadata = flow::meta(parsed)?;
            if !metadata.is_empty() {
                value["metadata"] = metadata.into();
            }
            // After everything that can be refused here, as this may ask the hub.
            if let Some(run) = caller::run(parsed)?
                && let Some(run) = caller::run_to_book(&connect()?, Some(run))?
            {
                value["runId"] = json!(run);
            }
            if needs_new_hub.is_some() || value.get("retention").is_some() {
                let status = match library::token_status(&connect()?) {
                    Err(problem) if problem.is(Code::HubTooOld) => Value::Null,
                    status => status?,
                };
                if let Some(what) = needs_new_hub
                    && !choosing::names(&status, choosing::BY_MATCH)
                {
                    return Err(choosing::too_old(what));
                }
                if value.get("retention").is_some()
                    && !choosing::names(&status, choosing::KEEPS_NOTHING)
                {
                    return Err(choosing::too_old("--retention"));
                }
                if let Some((option, _)) = choosing::unknown_to(&status, &value["match"]) {
                    return Err(choosing::too_old(&format!("--{option}")));
                }
            }
            if value.get("meta").is_some() && !choosing::offers(&connect()?, choosing::META)? {
                return Err(choosing::too_old("--booking-meta"));
            }
            value
        }
        "renew" if accepts_only(&["lease-seconds"]) => {
            json!({"leaseSeconds":length("lease-seconds")?})
        }
        "status" if accepts_only(&["wait-seconds"]) && parsed.value("wait-seconds").is_some() => {
            json!({"waitSeconds":seconds("wait-seconds","")?})
        }
        "status" | "cancel" | "close-run" | "revoke-handover" if accepts_only(&[]) => Value::Null,
        "wait" if accepts_only(&["wait-seconds", "any-change"]) => {
            let most = (parsed.value("wait-seconds"))
                .map(|_| seconds("wait-seconds", ""))
                .transpose()?;
            if most.is_some_and(|most| !(1..=LONGEST_WAIT_SECONDS).contains(&most)) {
                return Err(
                    format!("--wait-seconds takes 1 to {LONGEST_WAIT_SECONDS} with wait.").into(),
                );
            }
            return wait(&connect()?, id, parsed.has("any-change"), most);
        }
        "handover" if accepts_only(&["allow"]) => {
            let allow = parsed.value("allow").map_or(vec![], |list| {
                list.split(',').map(str::trim).collect::<Vec<_>>()
            });
            // Whoever a booking is handed to can never save its device.
            let given = |one: &&str| Feature::parse(one).is_some_and(|f| f != Feature::Baselines);
            if !allow.iter().all(given) {
                return Err(
                    "--allow takes files, ports, adb, commands, screen and egress, separated by commas."
                        .into(),
                );
            }
            json!({"allow":allow})
        }
        _ => return Err(USAGE.into()),
    };
    let client = connect()?;
    if matches!(*action, "handover" | "revoke-handover")
        && !choosing::offers(&client, choosing::HANDOVER)?
    {
        return Err(choosing::too_old("bookings handover"));
    }
    let pin = selection.get("preloadBuildId").map(|_| {
        ["sessionId", "revision", "preloadBuildId"].map(|key| (key, selection[key].clone()))
    });
    let receipt = library::booking(&client, action, id, selection)?;
    if let Some(expected) = pin
        && receipt["status"] != "interrupted"
        && expected
            .into_iter()
            .any(|(key, value)| receipt[key] != value)
    {
        return Err(Problem::new(
            Code::Changed,
            "The hub did not confirm the requested device, revision and build. Check the original booking before attaching.",
        ));
    }
    print_json(&receipt);
    Ok(exit::OK)
}

/// What the options ask the hub for, and what of it an older hub would not understand.
fn asked(parsed: &Parsed) -> Result<(Value, Option<&'static str>), Problem> {
    let describes = choosing::NAMES
        .iter()
        .any(|name| *name != "require" && choosing::given(parsed, name));
    let (session, revision) = (parsed.value("session"), parsed.value("revision"));
    let list = parsed.value("candidates");
    let named = session.is_some() || revision.is_some();
    if [named, list.is_some(), describes]
        .into_iter()
        .filter(|way| *way)
        .count()
        > 1
    {
        return Err("Say which device in one way: --session with --revision, --candidates, or what it must be, such as --platform ios.".into());
    }
    let mut new = None;
    let preload = parsed.value("preload-build").map(|value| {
        value.parse::<i64>().ok().filter(|id| *id > 0 && named)
            .ok_or("--preload-build needs a positive library build ID with --session and --revision.")
    }).transpose()?;
    let mut value = if named {
        json!({"sessionId":session.ok_or("Missing --session.")?,
            "revision":revision.ok_or("Missing --revision.")?})
    } else if let Some(list) = list {
        new = Some("--candidates");
        json!({"candidates":choosing::candidates(list)?})
    } else {
        new = Some("a booking without --session and --revision");
        let wanted = choosing::criteria(parsed, false)?;
        json!({"match":choosing::with_default_baseline(wanted)?})
    };
    if let Some(id) = preload {
        value["preloadBuildId"] = json!(id);
    }
    // Beside a named device; what a device must be holds its own.
    if value.get("match").is_none()
        && let Some(require) = parsed.value("require")
    {
        Requirements::parse(require)?;
        value["require"] = json!(require);
    }
    if let Some(tier) = choosing::tier(parsed, "keep", "except")? {
        new = new.or(Some("--service-tier of a booking"));
        value["serviceTier"] = choosing::asked_tier(&tier);
    }
    if let Some(label) = parsed.value("label") {
        if !choice::valid_label(label) {
            return Err(choice::LABEL_RULE.into());
        }
        new = new.or(Some("--label of a booking"));
        value["label"] = json!(label);
    }
    if choosing::keeps_nothing(parsed)? {
        value["retention"] = json!(choice::KEEP_NOTHING);
    }
    let meta = choosing::booking_meta(parsed)?;
    if !meta.is_empty() {
        value["meta"] = json!(meta);
    }
    Ok((value, new))
}

/// How long `bookings wait` waits unless it is told.
const USUAL_WAIT: Duration = Duration::from_secs(300);

/// What a person who waits wants to know about.
fn news(receipt: &Value) -> [&Value; 9] {
    [
        "/status",
        "/code",
        "/queuePosition",
        "/creation/stage",
        "/sessionId",
        "/expiresAt",
        "/handover",
        "/release",
        "/deviceDeleted",
    ]
    .map(|path| receipt.pointer(path).unwrap_or(&Value::Null))
}

/// Reads the booking until its device is there or it is over, or with `any` until anything about
/// it changed, and prints it as it is then. The exit status says whether there is a device.
/// Reading a booking does not keep it. It waits `most` seconds; left out, [`USUAL_WAIT`], and for a
/// device that a Mac makes as long as the hub allows for that.
fn wait(client: &HttpClient, id: &str, any: bool, most: Option<u64>) -> Result<i32, Problem> {
    let mut deadline = Instant::now() + most.map_or(USUAL_WAIT, Duration::from_secs);
    let first = library::booking(client, "status", id, Value::Null)?;
    let mut receipt = first.clone();
    let mut making = false;
    loop {
        if let Some(left) = creation::time_left(&receipt).filter(|_| most.is_none() && !making) {
            making = true;
            deadline = deadline.max(Instant::now() + left);
        }
        let status = receipt["status"].as_str().unwrap_or_default();
        let waiting = matches!(status, "pending" | "preparing");
        let done = match any {
            true => news(&receipt) != news(&first),
            false => !waiting,
        };
        // A booking that is over has no more news, but what is left of its release.
        let over = !waiting && !matches!(status, "reserved" | "attaching" | "attached");
        let settled = over && receipt["release"]["state"] != "pending";
        if done || settled {
            print_json(&receipt);
            return Ok(match any || !over {
                true => exit::OK,
                false => library::exit_of_ended(&receipt),
            });
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            print_json(&receipt);
            return Ok(if any { exit::OK } else { exit::NO_DEVICE });
        }
        // The hub answers early only when the status changes, so its place is looked up often.
        receipt = if any {
            std::thread::sleep(left.min(Duration::from_secs(1)));
            library::booking(client, "status", id, Value::Null)?
        } else {
            let seconds = left.as_secs().clamp(1, 5);
            library::booking(client, "status", id, json!({"waitSeconds":seconds}))?
        };
    }
}
