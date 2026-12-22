//! The `tether-fleet device` commands. `connect` starts a holder; every other command reads the
//! session records or sends one call to the holder's socket and prints its answer.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use tether_hub_link::dial::LONGEST_WAIT_SECONDS;
use tether_hub_link::refusal::Code;
use tether_hub_link::system::HostSystem;

use super::holder::{Config, Permissions, USUAL_CEILING, process_alive, process_start};
use super::store::{Record, Store, name_rule, now, valid_name};
use super::wire::{Answer, Call, exchange};
use super::{VERSION, exit};
use crate::defaults::LEASE_SECONDS;
use crate::http_client::HttpClient;
use crate::problem::{Problem, printable, wants_json};
use crate::spec::{self, Opt, Parsed};
use crate::token::Given;

/// The variable that names the session a command acts on.
pub const NAME_VARIABLE: &str = "TETHER_FLEET_DEVICE";
/// The longest booking any hub can be set to (`lease-max`); each hub refuses above its own.
const LONGEST_LEASE: u64 = 43_200;
const MAX_FLOW: u64 = 1024 * 1024;
/// Ended sessions older than this are removed when connecting.
const PRUNE_AFTER: i64 = 86_400;

pub const OPTIONS: &[Opt] = &[
    Opt::value("hub", "origin", "Trusted Fleet origin."),
    crate::token::OPTION,
    Opt::flag("json", "Print machine-readable output."),
    Opt::flag("help", "Show command help.").short('h'),
    Opt::value(
        "name",
        "name",
        "The device session to act on (default: TETHER_FLEET_DEVICE, or the only one).",
    )
    .short('n'),
    // Selection, as in flow run.
    Opt::value("session", "id", "Hold this session ID."),
    Opt::value(
        "revision",
        "revision",
        "Check the discovery revision with --session.",
    ),
    Opt::value("device", "name", "Exact fleet device name.").short('d'),
    Opt::value("platform", "platform", "ios or android."),
    crate::flow::KIND,
    crate::flow::MODEL,
    crate::flow::MIN_OS,
    crate::flow::MAX_OS,
    crate::flow::CAPABILITIES,
    crate::flow::TAG,
    Opt::value(
        "require",
        "key=value,...",
        "Hold only a device whose host meets these requirements.",
    ),
    // Booking.
    Opt::value(
        "booking",
        "id",
        "Attach an existing reservation; needs --session and --revision.",
    ),
    Opt::value(
        "wait",
        "seconds",
        "Queue up to 0–3600 seconds for a busy device, if the hub allows it (default: the hub's queue-wait, else 0).",
    ),
    Opt::flag(
        "boot",
        "Boot the device after connecting if it is shut down.",
    ),
    Opt::value(
        "lease-seconds",
        "seconds",
        "Connection time, up to 43200 seconds as the hub allows (default: the hub's own, or 600).",
    ),
    Opt::value(
        "max-lease-seconds",
        "seconds",
        "Allow renewals up to this total, at most 43200 seconds as the hub allows.",
    ),
    Opt::value(
        "run",
        "id",
        "Group the booking under a run ID from bookings new-id.",
    ),
    crate::flow::META,
    Opt::flag(
        "keep",
        "Renew the booking at half its time, up to --max-lease-seconds.",
    ),
    Opt::value(
        "idle",
        "seconds",
        "Disconnect after this many seconds without a command. The Mac ends an idle hold anyway, usually after 300.",
    ),
    Opt::value("bind-pid", "pid", "Disconnect when this process exits."),
    Opt::flag(
        "physical",
        "Hold a real lab phone that your token's pool names, never a virtual device.",
    ),
    Opt::value(
        "typing",
        "auto|direct|keys",
        "How device type enters text on this hold. direct needs the Mac's opt-in and works only for the app under test on a simulator. Default auto.",
    ),
    // Permissions, fixed when connecting.
    Opt::flag("allow-screenshots", "Allow device screenshot."),
    Opt::flag(
        "allow-installs",
        "Allow device install, subject to Mac approval.",
    ),
    Opt::flag(
        "allow-clear-state",
        "Allow clear_state in device flow, subject to Mac approval.",
    ),
    Opt::flag("allow-recordings", "Allow device record."),
    Opt::value(
        "allow-files",
        "folder",
        "Allow device files, with local files inside this folder only.",
    ),
    Opt::flag(
        "allow-ports",
        "Allow device forward and device reverse (simulators and emulators).",
    ),
    Opt::flag(
        "share-live",
        "Share a live view of this hold with the team.",
    ),
    Opt::flag(
        "live-grid",
        "Show this hold in the team's live grid; needs --share-live.",
    ),
    Opt::flag(
        "share-verified-flows",
        "Share verified flows; needs --share-live and --allow-clear-state.",
    ),
    // Actions.
    Opt::value("output", "file", "Where to save a screenshot or recording.").short('o'),
    Opt::value("format", "format", "png or jpeg."),
    Opt::flag("force", "Replace an existing file or entry."),
    Opt::flag("close", "End the port rule of this device port."),
    Opt::value(
        "id",
        "identifier",
        "Tap the element with this accessibility identifier.",
    ),
    Opt::value("label", "label", "Tap the element with this label."),
    Opt::value("x", "points", "Tap at this horizontal position."),
    Opt::value("y", "points", "Tap at this vertical position."),
    Opt::value(
        "hold-ms",
        "ms",
        "Hold the tap for a long press, 1–60000 ms.",
    ),
    Opt::value(
        "at",
        "x,y",
        "Where inside the element to tap, as fractions from 0 to 1.",
    ),
    Opt::value("from", "x,y", "Where a swipe starts."),
    Opt::value("to", "x,y", "Where a swipe ends."),
    Opt::value("duration", "ms", "How long a swipe takes, 1–60000 ms."),
    Opt::flag("clear", "Replace the field's contents when typing."),
    Opt::flag("stdin", "Read UTF-8 text from stdin."),
    Opt::value("file", "path", "Read UTF-8 text from a file."),
    Opt::value("build", "id", "A library build ID, for launch and flow."),
    Opt::value(
        "env",
        "KEY=VALUE",
        "Launch with this APP_ or QA_ variable (iOS simulators).",
    ),
    Opt::value(
        "arg",
        "NAME=VALUE",
        "Launch with this argument, which restarts the app.",
    ),
    Opt::value(
        "wait-seconds",
        "seconds",
        "How long a launch waits for the app to draw, 1–120.",
    ),
    Opt::flag("all", "Disconnect every device session."),
];

pub const HELP: &str = "tether-fleet device — hold one Fleet device and act on it, one command at a time

  device connect NAME      [selection] [--wait S] [--boot] [--lease-seconds S] [--keep] [--meta KEY=VALUE] [permissions]
                           Hold a device in the background under a local NAME
  device connect NAME --booking ID --session ID --revision REV
                           Attach a reservation made with bookings create
  device connect NAME --physical
                           Hold a real lab phone your token's pool names
  device list              Every device session on this machine
  device status [NAME]     Device, time left, last action and why it ended
  device disconnect [NAME] Release the device (--all for every session)

  device elements          The screen's elements, with refs such as @e3
  device screenshot [FILE] Save the screen (--allow-screenshots)
  device tap TEXT|@eN      Or --id ID, --label TEXT, --x X --y Y; --hold-ms for a long press,
                           --at X,Y for a place inside the element
  device swipe --from X,Y --to X,Y [--duration MS]
  device type TEXT [--clear]  Or --stdin, or --file PATH: keeps a password out of the process list
  device key NAME          A keyboard key, such as return
  device button NAME       A hardware button, such as home
  device keyboard hide|toggle
  device rotate landscape_left
  device boot | shutdown
  device install BUILD_ID  (--allow-installs)
  device launch BUNDLE_ID  Or --build ID; --env APP_NAME=VALUE or --arg
                           NAME=VALUE restarts the app with it; --wait-seconds S
  device terminate BUNDLE_ID  End a running app
  device open URL          Open a link, with approval on the Mac
  device restart BUILD_ID  Restart the device and install that build again, with its data
                           cleared (--allow-installs --allow-clear-state)
  device flow FILE         Run one flow file [--build ID]
  device record start | stop FILE  (--allow-recordings)
  device files list        What this hold keeps on the Mac (--allow-files FOLDER, for all of these)
  device files put FILE [NAME] | get NAME FILE | delete NAME
  device files push-app NAME APP PATH | pull-app APP PATH NAME
                           Copy into or out of an app's data folder
  device files add-media NAME | install NAME
  device reverse DEVICE_PORT[:LOCAL_PORT]
                           Let apps on the device reach a server on this computer (--allow-ports)
  device forward [LOCAL_PORT:]DEVICE_PORT
                           Reach a server on the device from this computer (--allow-ports)
  device reverse | forward --close DEVICE_PORT
  device ports             The open port rules, and why one ended

Actions act on --name NAME, else TETHER_FLEET_DEVICE, else the only device session.
One action runs at a time. A command stopped with Control-C leaves its action running:
device status shows its outcome, and device disconnect stops it and releases the device.
Exit status 8: the hold ended or the outcome is unknown. 9: no such device session.
10: refused. 11: no device was free. With --json a failure is one object on standard error.";

/// The text for `device type`: given, from stdin or from a file, as `tether type` takes it. Text
/// from stdin or a file stays out of the process list, so use one of them for a password.
fn typed_text(parsed: &Parsed, rest: &[&str]) -> Result<String, Problem> {
    use std::io::Read;
    // A request to the device is at most 64 KiB, with its other fields.
    const LIMIT: u64 = 60 * 1024;
    let read = |source: &mut dyn Read, from: &str| {
        let mut text = String::new();
        source
            .take(LIMIT + 1)
            .read_to_string(&mut text)
            .map_err(|_| usage(format!("could not read UTF-8 text from {from}")))?;
        if text.len() as u64 > LIMIT {
            return Err(usage("the text is longer than 60 KiB"));
        }
        Ok(text)
    };
    match (rest, parsed.has("stdin"), parsed.value("file")) {
        ([text], false, None) => Ok((*text).to_owned()),
        ([], true, None) => read(&mut std::io::stdin(), "stdin"),
        ([], false, Some(path)) => {
            let mut file = std::fs::File::open(path)
                .map_err(|_| usage("could not read UTF-8 text from the --file path"))?;
            read(&mut file, "the --file path")
        }
        _ => Err(usage("give exactly one of text, --stdin or --file")),
    }
}

/// Runs `tether-fleet device ...`. `origin` resolves `--hub`, `TETHER_HUB_URL` and the saved
/// origin as the other commands do.
pub fn run(
    args: &[String],
    given: &Given,
    origin: &dyn Fn(Option<&str>) -> Result<String, String>,
) -> i32 {
    // The holder is this program started as `device __hold` by `device connect`.
    if args
        .iter()
        .skip_while(|arg| *arg != "device")
        .nth(1)
        .is_some_and(|arg| arg == "__hold")
    {
        return super::holder::main(given.resolve(None).ok().flatten());
    }
    let json = wants_json(args);
    let fail = |message: String| usage(message).report("tether-fleet", json);
    let parsed = match spec::parse(args, &OPTIONS.iter().collect::<Vec<_>>()) {
        Ok(parsed) => parsed,
        Err(error) => {
            return fail(format!("{error}; try tether-fleet device --help"));
        }
    };
    if parsed.has("help") {
        println!("{HELP}\n\nOptions:");
        for option in OPTIONS {
            let value = option
                .value
                .map(|value| format!(" <{value}>"))
                .unwrap_or_default();
            println!("  --{}{value}\n      {}", option.long, option.help);
        }
        return exit::OK;
    }
    for option in OPTIONS {
        if !matches!(option.long, "env" | "arg" | "meta") && parsed.values(option.long).len() > 1 {
            return fail(format!("pass --{} only once", option.long));
        }
    }
    let words = parsed
        .positionals
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if words.first() != Some(&"device") || !parsed.rest.is_empty() {
        return fail("unexpected arguments; try tether-fleet device --help".into());
    }
    let Some(&verb) = words.get(1) else {
        println!("{HELP}");
        return exit::USAGE;
    };
    let rest = &words[2..];
    let store = match Store::open() {
        Ok(store) => store,
        Err(message) => return fail(message),
    };
    let result = match verb {
        "connect" => given
            .resolve(parsed.value("token-file"))
            .map_err(usage)
            .and_then(|token| connect(&parsed, rest, token.as_deref(), origin, &store)),
        "list" => list(&parsed, rest, &store),
        "status" => status(&parsed, rest, &store),
        "disconnect" => disconnect(&parsed, rest, &store),
        _ => action(&parsed, verb, rest, &store),
    };
    result.unwrap_or_else(|problem| problem.report("tether-fleet", json))
}

type Outcome = Result<i32, Problem>;

fn usage(message: impl Into<String>) -> Problem {
    Problem::new(Code::Usage, message)
}

fn failed(message: impl Into<String>) -> Problem {
    Problem::new(Code::ActionFailed, message)
}

/// Options that only some commands take.
fn only(parsed: &Parsed, allowed: &[&str], command: &str) -> Result<(), Problem> {
    for option in OPTIONS {
        let given = parsed.has(option.long) || !parsed.values(option.long).is_empty();
        if given
            && !matches!(option.long, "hub" | "json" | "help")
            && !allowed.contains(&option.long)
        {
            return Err(usage(format!(
                "--{} does not apply to device {command}",
                option.long
            )));
        }
    }
    Ok(())
}

fn number(
    parsed: &Parsed,
    name: &str,
    range: std::ops::RangeInclusive<u64>,
) -> Result<Option<u64>, Problem> {
    parsed
        .value(name)
        .map(|text| {
            text.parse::<u64>()
                .ok()
                .filter(|value| range.contains(value))
                .ok_or_else(|| {
                    usage(format!(
                        "--{name} needs a whole number from {} to {}",
                        range.start(),
                        range.end()
                    ))
                })
        })
        .transpose()
}

/// The session a command acts on: the given name, else TETHER_FLEET_DEVICE, else the only live
/// one (or the only one at all, so that its end can be explained).
fn resolve(store: &Store, given: Option<&str>) -> Result<String, Problem> {
    let from_env = std::env::var(NAME_VARIABLE)
        .ok()
        .filter(|name| !name.is_empty());
    if let Some(name) = given.map(str::to_owned).or(from_env) {
        if !valid_name(&name) {
            return Err(usage(name_rule()));
        }
        return Ok(name);
    }
    let names = store.names();
    let live = names
        .iter()
        .filter(|name| store.alive(name))
        .cloned()
        .collect::<Vec<_>>();
    match (live.as_slice(), names.as_slice()) {
        ([one], _) | ([], [one]) => Ok(one.clone()),
        ([], []) => Err(Problem::new(
            Code::NoSession,
            "No device session. Run tether-fleet device connect NAME first.",
        )),
        ([], _) => Err(Problem::new(
            Code::NoSession,
            "No device session is held. Run tether-fleet device connect NAME first.",
        )),
        (several, _) => Err(usage(format!(
            "Several device sessions are held ({}). Pass --name NAME or set {NAME_VARIABLE}.",
            several.join(", ")
        ))),
    }
}

fn no_session(name: &str) -> Problem {
    Problem::new(Code::NoSession, format!("No device session named {name}."))
}

fn time_left(record: &Record) -> Option<i64> {
    (record.state == "held")
        .then_some(record.expires_at?)
        .map(|end| (end - now()).max(0))
}

fn duration(seconds: i64) -> String {
    if seconds >= 60 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

/// A short line or a field that came from the hub: no control characters, bounded.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect()
}

fn summary(record: &Record) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or_default();
    value["timeLeftSeconds"] = json!(time_left(record));
    value
}

fn list(parsed: &Parsed, rest: &[&str], store: &Store) -> Outcome {
    only(parsed, &[], "list")?;
    if !rest.is_empty() {
        return Err(usage("device list takes no arguments"));
    }
    let records = store
        .names()
        .iter()
        .filter_map(|name| store.current(name))
        .collect::<Vec<_>>();
    if parsed.has("json") {
        println!(
            "{}",
            json!({"items": records.iter().map(summary).collect::<Vec<_>>()})
        );
        return Ok(exit::OK);
    }
    if records.is_empty() {
        println!("No device sessions.");
    }
    for record in &records {
        let left = time_left(record)
            .map(duration)
            .unwrap_or_else(|| "-".into());
        let last = record
            .last_action
            .as_ref()
            .map(|last| format!("{}: {}", last.action, last.outcome))
            .unwrap_or_else(|| "-".into());
        println!(
            "{:<16} {:<10} {:<28} {:>8}  {}",
            record.name,
            record.state,
            clean(record.device.as_deref().unwrap_or("-")),
            left,
            last
        );
    }
    Ok(exit::OK)
}

fn status(parsed: &Parsed, rest: &[&str], store: &Store) -> Outcome {
    only(parsed, &["name"], "status")?;
    if rest.len() > 1 || (rest.len() == 1 && parsed.value("name").is_some()) {
        return Err(usage("device status takes one NAME"));
    }
    let name = resolve(store, rest.first().copied().or(parsed.value("name")))?;
    let Some(record) = store.current(&name) else {
        return Err(no_session(&name));
    };
    if parsed.has("json") {
        println!("{}", summary(&record));
        return Ok(exit::OK);
    }
    println!("{}: {}", record.name, record.state);
    if let Some(device) = &record.device {
        let platform = record
            .platform
            .as_deref()
            .map(|p| format!(" ({})", clean(p)))
            .unwrap_or_default();
        println!("  device     {}{platform}", clean(device));
    }
    if let Some(host) = &record.host {
        match &record.host_system {
            Some(system) => println!("  machine    {} ({})", clean(host), clean(system)),
            None => println!("  Mac        {}", clean(host)),
        }
    }
    if let Some(session) = &record.session_id {
        println!("  session    {session}");
    }
    if let Some(booking) = &record.booking_id {
        println!("  booking    {booking}");
    }
    let since = record.connected_at.unwrap_or(record.since);
    println!(
        "  since      {} ({} ago)",
        clock(since),
        duration((now() - since).max(0))
    );
    if let Some(left) = time_left(&record) {
        let ceiling = match (record.keep, record.max_lease_seconds) {
            (true, Some(max)) => format!(", renewed up to {max}s in total"),
            _ => String::new(),
        };
        println!("  time left  {}{ceiling}", duration(left));
    }
    if !record.permissions.is_empty() {
        println!("  allowed    {}", record.permissions.join(", "));
    }
    if let Some(limit) = record.idle_limit_seconds {
        println!("  idle limit {limit}s on the {}", host_noun(&record));
    }
    if let Some(last) = &record.last_action {
        println!(
            "  last       {}: {} at {}",
            last.action,
            last.outcome,
            clock(last.at)
        );
    }
    if let Some(problem) = &record.renewal_problem {
        println!("  renewal    {}", clean(problem));
    }
    if let Some(reason) = &record.reason {
        println!("  ended      {}", clean(reason));
    }
    Ok(exit::OK)
}

/// The machine that has the device, for a person.
fn host_noun(record: &Record) -> &'static str {
    match HostSystem::from_word(record.host_system.as_deref()) {
        Some(system) => system.noun(),
        None => "machine",
    }
}

fn clock(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|time| time.format("%H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

fn disconnect(parsed: &Parsed, rest: &[&str], store: &Store) -> Outcome {
    only(parsed, &["name", "all"], "disconnect")?;
    let names = if parsed.has("all") {
        if !rest.is_empty() || parsed.value("name").is_some() {
            return Err(usage("pass a NAME or --all, not both"));
        }
        store.names()
    } else {
        if rest.len() > 1 {
            return Err(usage("device disconnect takes one NAME"));
        }
        vec![resolve(
            store,
            rest.first().copied().or(parsed.value("name")),
        )?]
    };
    let json = parsed.has("json");
    let mut code = exit::OK;
    for name in names {
        let Some(record) = store.current(&name) else {
            if parsed.has("all") {
                continue;
            }
            return Err(no_session(&name));
        };
        if record.state == "ended" {
            // The record is written just before the holder exits.
            wait_until_free(store, &name, Duration::from_secs(30));
            if !parsed.has("all") {
                let reason = clean(record.reason.as_deref().unwrap_or("no reason recorded."));
                report(
                    &Answer::done(format!("{name} had already ended: {reason}")),
                    json,
                );
            }
            continue;
        }
        let sent = if record.state == "connecting" {
            stop_connecting(&record).map(Some)
        } else {
            deliver(store, &name, "disconnect", Map::new())
        };
        let answer = match sent {
            Ok(Some(answer)) => answer,
            // The holder was exiting already and did not read this command. Its record says how
            // the hold ended.
            Ok(None) => {
                wait_until_free(store, &name, Duration::from_secs(30));
                match store.current(&name) {
                    Some(Record {
                        state,
                        reason: Some(reason),
                        ..
                    }) if state == "ended" && reason != super::store::CRASHED => {
                        Answer::done(format!("{name} had already ended: {}", clean(&reason)))
                    }
                    _ => lost(&name, "disconnect"),
                }
            }
            Err(problem) => {
                // The holder may be ending on its own since the check above.
                if wait_until_free(store, &name, Duration::from_secs(30)) {
                    report(&Answer::done(format!("{name} had already ended.")), json);
                    continue;
                }
                code = code.max(problem.report("tether-fleet", json));
                continue;
            }
        };
        code = code.max(report(&answer, json));
        // Return only when the name is free, so that a script can connect it again at once.
        if !wait_until_free(store, &name, Duration::from_secs(30)) {
            let late = Problem::new(
                Code::ActionFailed,
                format!(
                    "The holder of {name} has not exited after 30 seconds. tether-fleet device status {name} shows ended once it has."
                ),
            );
            code = code.max(late.report("tether-fleet", json));
        }
    }
    Ok(code)
}

/// Stops a holder that still waits for its device: SIGTERM makes it cancel the booking first. The
/// caller saw that a holder has the name, but the record may still be that of an earlier one that
/// crashed, so the signal goes only to the process the record names, started when it says.
fn stop_connecting(record: &Record) -> Result<Answer, Problem> {
    let Some(started) = record.pid_started else {
        return Err(usage(format!(
            "The holder of {} is from an older version and did not record when it started, so no signal was sent. It stops when its wait ends, or stop process {} yourself.",
            record.name, record.pid
        )));
    };
    if !process_alive(record.pid, started) {
        return Err(usage(format!(
            "Process {} is no longer the holder of {}, so no signal was sent. Try again.",
            record.pid, record.name
        )));
    }
    let stopped = rustix::process::Pid::from_raw(record.pid as i32).is_some_and(|pid| {
        rustix::process::kill_process(pid, rustix::process::Signal::TERM).is_ok()
    });
    if !stopped {
        return Err(usage(format!("Cannot stop the holder of {}.", record.name)));
    }
    Ok(Answer::done(format!("Stopped connecting {}.", record.name)))
}

fn wait_until_free(store: &Store, name: &str, limit: Duration) -> bool {
    let start = Instant::now();
    while store.alive(name) {
        if start.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Sends one call to a holder. A failure before the call reached the holder is an error; a holder
/// that went away after it may have is an answer with the outcome unknown.
fn call(
    store: &Store,
    name: &str,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<Answer, Problem> {
    Ok(deliver(store, name, tool, arguments)?.unwrap_or_else(|| lost(name, tool)))
}

fn lost(name: &str, tool: &str) -> Answer {
    let problem = Problem::new(
        Code::OutcomeUnknown,
        format!(
            "The holder of {name} stopped during {}; the outcome is unknown. Check the device before repeating it.",
            super::holder::command(tool)
        ),
    );
    Answer::failed("unknown", &problem)
}

/// The holder's answer, or `None` when it went away without one.
fn deliver(
    store: &Store,
    name: &str,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<Option<Answer>, Problem> {
    if !valid_name(name) {
        return Err(usage(name_rule()));
    }
    let Some(record) = store.current(name) else {
        return Err(Problem::new(
            Code::NoSession,
            format!(
                "No device session named {name}. Run tether-fleet device connect {name} first."
            ),
        ));
    };
    let ended = |record: &Record| {
        Problem::new(
            Code::HoldEnded,
            format!(
                "{name} has ended: {} Run tether-fleet device connect {name} to hold a device again.",
                clean(record.reason.as_deref().unwrap_or("no reason recorded."))
            ),
        )
    };
    if record.state == "ended" {
        return Err(ended(&record));
    }
    let connecting = || {
        Problem::new(
            Code::SessionBusy,
            format!("{name} is still connecting. Try again when device connect returns."),
        )
    };
    // The socket exists already, but a command must not wait in it and act minutes later.
    if record.state == "connecting" {
        return Err(connecting());
    }
    let socket = store.socket(name).map_err(usage)?;
    let private = std::fs::symlink_metadata(&socket).is_ok_and(|meta| {
        use std::os::unix::fs::FileTypeExt;
        meta.file_type().is_socket()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0
    });
    let stream = if private {
        UnixStream::connect(&socket).ok()
    } else {
        None
    };
    let Some(mut stream) = stream else {
        return match store.current(name) {
            Some(record) if record.state == "ended" => Err(ended(&record)),
            Some(record) if record.state == "connecting" => Err(connecting()),
            // A holder stops listening when its hold ends and then releases the device.
            _ if private => Err(Problem::new(
                Code::HoldEnded,
                format!("{name} is ending. Nothing was sent."),
            )),
            _ => Err(usage(format!(
                "Cannot reach the holder of {name}. Its socket is missing or not private; run tether-fleet device disconnect {name}."
            ))),
        };
    };
    if stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .is_err()
    {
        return Err(usage("Cannot use the device session's socket."));
    }
    let request = Call {
        version: VERSION.into(),
        tool: tool.into(),
        arguments,
    };
    Ok(exchange(&mut stream, &request))
}

/// Prints an answer: on stdout when it succeeded, on stderr otherwise.
fn report(answer: &Answer, json: bool) -> i32 {
    if let (true, Some(problem)) = (json, &answer.problem) {
        let mut value = problem.clone();
        value["outcome"] = json!(answer.outcome);
        eprintln!("{value}");
    } else if json {
        println!(
            "{}",
            json!({"outcome":answer.outcome,"code":answer.code,"text":answer.text})
        );
    } else if let Some(text) = &answer.text {
        let text = printable(text);
        if answer.code == exit::OK {
            println!("{text}");
        } else {
            eprintln!("tether-fleet: {text}");
        }
    }
    answer.code
}

fn action(parsed: &Parsed, verb: &str, rest: &[&str], store: &Store) -> Outcome {
    let mut arguments = Map::new();
    let mut save: Option<(String, bool)> = None;
    let mut recording: Option<(String, bool)> = None;
    let mut allowed = vec!["name"];
    let one = |rest: &[&str], what: &str| -> Result<String, Problem> {
        match rest {
            [value] => Ok((*value).to_owned()),
            _ => Err(usage(format!("device {verb} needs one {what}"))),
        }
    };
    let tool = match verb {
        "elements" | "boot" | "shutdown" => {
            if !rest.is_empty() {
                return Err(usage(format!("device {verb} takes no arguments")));
            }
            match verb {
                "elements" => "query_ui_tree",
                "boot" => "boot_device",
                _ => "shutdown_device",
            }
        }
        "screenshot" => {
            allowed.extend(["output", "format", "force"]);
            let file = match (rest, parsed.value("output")) {
                ([], Some(file)) => file.to_owned(),
                ([file], None) => (*file).to_owned(),
                ([], None) => {
                    let kind = match parsed.value("format") {
                        Some("jpeg") => "jpg",
                        _ => "png",
                    };
                    let now = chrono::Local::now();
                    format!("tether-screenshot-{}.{kind}", now.format("%Y%m%d-%H%M%S"))
                }
                _ => return Err(usage("device screenshot takes one FILE")),
            };
            let format = match parsed.value("format") {
                Some(format @ ("png" | "jpeg")) => format.to_owned(),
                Some(_) => return Err(usage("--format is png or jpeg")),
                None if file.ends_with(".jpg") || file.ends_with(".jpeg") => "jpeg".into(),
                None => "png".into(),
            };
            arguments.insert("format".into(), json!(format));
            refuse_existing(&file, parsed.has("force"))?;
            save = Some((file, parsed.has("force")));
            "screenshot"
        }
        "tap" => {
            allowed.extend(["id", "label", "x", "y", "hold-ms", "at"]);
            match rest {
                [] => {}
                [target] if target.starts_with("@e") => {
                    arguments.insert("ref".into(), json!(target));
                }
                [text] => {
                    arguments.insert("text".into(), json!(text));
                }
                _ => {
                    return Err(usage(
                        "device tap takes one TEXT or @eN; quote text with spaces",
                    ));
                }
            }
            if let Some(id) = parsed.value("id") {
                arguments.insert("identifier".into(), json!(id));
            }
            if let Some(label) = parsed.value("label") {
                arguments.insert("label".into(), json!(label));
            }
            match (parsed.value("x"), parsed.value("y")) {
                (Some(x), Some(y)) => {
                    arguments.insert("x".into(), json!(coordinate(x)?));
                    arguments.insert("y".into(), json!(coordinate(y)?));
                }
                (None, None) => {}
                _ => return Err(usage("pass --x and --y together")),
            }
            // A point is one target in two fields.
            if arguments.len() - usize::from(arguments.contains_key("y")) != 1 {
                return Err(usage(
                    "device tap needs exactly one target: TEXT, @eN, --id, --label or --x and --y",
                ));
            }
            if let Some(at) = parsed.value("at") {
                let (x, y) = point(at)?;
                if arguments.contains_key("x") || x > 1.0 || y > 1.0 {
                    return Err(usage(
                        "--at takes two fractions from 0 to 1 inside an element, such as 0.9,0.5",
                    ));
                }
                arguments.insert("at".into(), json!([x, y]));
            }
            if let Some(hold) = number(parsed, "hold-ms", 1..=60_000)? {
                arguments.insert("holdMs".into(), json!(hold));
            }
            "tap"
        }
        "swipe" => {
            allowed.extend(["from", "to", "duration"]);
            if !rest.is_empty() {
                return Err(usage("device swipe takes --from X,Y and --to X,Y"));
            }
            let (Some(from), Some(to)) = (parsed.value("from"), parsed.value("to")) else {
                return Err(usage("device swipe needs --from X,Y and --to X,Y"));
            };
            let (from_x, from_y) = point(from)?;
            let (to_x, to_y) = point(to)?;
            arguments.extend([
                ("from_x".into(), json!(from_x)),
                ("from_y".into(), json!(from_y)),
                ("to_x".into(), json!(to_x)),
                ("to_y".into(), json!(to_y)),
            ]);
            if let Some(ms) = number(parsed, "duration", 1..=60_000)? {
                arguments.insert("duration_ms".into(), json!(ms));
            }
            "swipe"
        }
        "type" => {
            allowed.extend(["clear", "stdin", "file"]);
            arguments.insert("text".into(), json!(typed_text(parsed, rest)?));
            if parsed.has("clear") {
                arguments.insert("clear".into(), json!(true));
            }
            "type_text"
        }
        "key" => {
            arguments.insert("key".into(), json!(one(rest, "key NAME")?));
            "press_key"
        }
        "button" => {
            arguments.insert("button".into(), json!(one(rest, "button NAME")?));
            "press_button"
        }
        "keyboard" => match one(rest, "of hide or toggle")?.as_str() {
            "hide" => "hide_keyboard",
            "toggle" => "toggle_keyboard",
            _ => return Err(usage("device keyboard takes hide or toggle")),
        },
        "install" => {
            arguments.insert("buildId".into(), json!(build_id(&one(rest, "BUILD_ID")?)?));
            "install_app"
        }
        "launch" => {
            allowed.extend(["build", "env", "arg", "wait-seconds"]);
            match (rest, parsed.value("build")) {
                ([bundle], None) => {
                    arguments.insert("bundle_id".into(), json!(bundle));
                }
                ([], Some(build)) => {
                    arguments.insert("buildId".into(), json!(build_id(build)?));
                }
                _ => return Err(usage("device launch takes a BUNDLE_ID or --build ID")),
            }
            for (option, field) in [("env", "environment"), ("arg", "arguments")] {
                let mut values = Map::new();
                for pair in parsed.values(option) {
                    let Some((key, value)) = pair.split_once('=') else {
                        return Err(usage(format!("--{option} takes NAME=VALUE")));
                    };
                    values.insert(key.into(), json!(value));
                }
                if !values.is_empty() {
                    arguments.insert(field.into(), Value::Object(values));
                }
            }
            if let Some(wait) = number(parsed, "wait-seconds", 1..=120)? {
                arguments.insert("wait_seconds".into(), json!(wait));
            }
            "launch_app"
        }
        "terminate" => {
            arguments.insert("bundle_id".into(), json!(one(rest, "BUNDLE_ID")?));
            "terminate_app"
        }
        "open" => {
            arguments.insert("url".into(), json!(one(rest, "URL")?));
            "open_url"
        }
        "rotate" => {
            arguments.insert("orientation".into(), json!(one(rest, "ORIENTATION")?));
            "rotate"
        }
        "restart" => {
            arguments.insert("buildId".into(), json!(build_id(&one(rest, "BUILD_ID")?)?));
            "restart_with_build"
        }
        "flow" => {
            allowed.push("build");
            let file = one(rest, "flow FILE")?;
            arguments.insert("yaml".into(), json!(read_flow(&file)?));
            if let Some(build) = parsed.value("build") {
                arguments.insert("buildId".into(), json!(build_id(build)?));
            }
            "run_flow"
        }
        "record" => {
            allowed.extend(["output", "force"]);
            match (rest, parsed.value("output")) {
                (["start"], None) => "start_recording",
                (["stop", file], None) => {
                    refuse_existing(file, parsed.has("force"))?;
                    recording = Some(((*file).to_owned(), parsed.has("force")));
                    "stop_recording"
                }
                (["stop"], Some(file)) => {
                    refuse_existing(file, parsed.has("force"))?;
                    recording = Some((file.to_owned(), parsed.has("force")));
                    "stop_recording"
                }
                _ => return Err(usage("use device record start, or device record stop FILE")),
            }
        }
        "files" => {
            allowed.push("force");
            arguments = files_arguments(rest, parsed.has("force"))?;
            "device_files"
        }
        "ports" => {
            if !rest.is_empty() {
                return Err(usage("device ports takes no arguments"));
            }
            arguments.insert("action".into(), json!("list"));
            "device_ports"
        }
        "forward" | "reverse" => {
            allowed.push("close");
            arguments = rule_arguments(verb, &one(rest, "port")?, parsed.has("close"))?;
            "device_ports"
        }
        _ => {
            return Err(usage(
                "unknown device command; try tether-fleet device --help",
            ));
        }
    };
    only(parsed, &allowed, verb)?;
    let name = resolve(store, parsed.value("name"))?;
    let mut answer = call(store, &name, tool, arguments)?;
    if answer.code == exit::OK {
        if let Some((file, force)) = &save {
            let Some(image) = answer.image.take() else {
                return Err(failed("The device sent no image."));
            };
            let bytes = STANDARD
                .decode(image.data.as_bytes())
                .map_err(|_| failed("The device sent an invalid image."))?;
            write_new(file, &mut bytes.as_slice(), *force)?;
            answer.text = Some(format!("Saved {file} ({} bytes).", bytes.len()));
        }
        if let Some((file, force)) = &recording {
            answer.text = Some(keep_recording(answer.text.as_deref(), file, *force)?);
        }
        if matches!(tool, "device_files" | "device_ports") && !parsed.has("json") {
            answer.text = answer.text.as_deref().map(channel_text);
        }
    }
    Ok(report(&answer, parsed.has("json")))
}

/// The `device_files` call of `device files ...`. Local paths are made absolute here, because the
/// holder runs in another folder.
fn files_arguments(rest: &[&str], replace: bool) -> Result<Map<String, Value>, Problem> {
    let local = |path: &str| {
        std::path::absolute(path)
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned))
            .ok_or_else(|| usage("Use a local path that is valid UTF-8."))
    };
    let mut call = match rest {
        ["list"] => json!({"action":"list"}),
        ["put", file, name @ ..] if name.len() <= 1 => {
            let path = local(file)?;
            let name = match name {
                [name] => (*name).to_owned(),
                _ => Path::new(&path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| usage("name the entry: device files put FILE NAME"))?
                    .to_owned(),
            };
            json!({"action":"put","path":path,"name":name})
        }
        ["get", name, file] => json!({"action":"get","name":name,"path":local(file)?}),
        ["delete", name] => json!({"action":"delete","name":name}),
        ["push-app", name, app, path] => {
            json!({"action":"push_app","name":name,"app":app,"path":path})
        }
        ["pull-app", app, path, name] => {
            json!({"action":"pull_app","app":app,"path":path,"name":name})
        }
        ["add-media", name] => json!({"action":"add_media","name":name}),
        ["install", name] => json!({"action":"install","name":name}),
        _ => {
            return Err(usage(
                "use device files list, put FILE [NAME], get NAME FILE, delete NAME, push-app NAME APP PATH, pull-app APP PATH NAME, add-media NAME or install NAME",
            ));
        }
    };
    if replace {
        if !matches!(rest[0], "put" | "get" | "pull-app") {
            return Err(usage(format!(
                "--force does not apply to device files {}",
                rest[0]
            )));
        }
        call["replace"] = json!(true);
    }
    Ok(call.as_object().cloned().unwrap_or_default())
}

/// The `device_ports` call of `device forward` and `device reverse`. The first port is the one
/// that listens, as in `ssh -L` and `ssh -R`.
fn rule_arguments(
    direction: &str,
    ports: &str,
    close: bool,
) -> Result<Map<String, Value>, Problem> {
    let (first, second) = match ports.split_once(':') {
        Some((first, second)) => (first, Some(second)),
        None => (ports, None),
    };
    let (device, local) = match (direction, second) {
        ("forward", Some(device)) => (device, Some(first)),
        _ => (first, second),
    };
    let device = device
        .parse::<u16>()
        .ok()
        .filter(|port| *port >= tether_hub_link::lease::MIN_DEVICE_PORT)
        .ok_or_else(|| usage("a device port is a number from 1024 to 65535"))?;
    let mut call = Map::new();
    call.insert("devicePort".into(), json!(device));
    if close {
        if local.is_some() {
            return Err(usage(format!(
                "device {direction} --close takes only the device port"
            )));
        }
        call.insert("action".into(), json!("close"));
        call.insert("direction".into(), json!(direction));
        return Ok(call);
    }
    call.insert("action".into(), json!(direction));
    if let Some(local) = local {
        let lowest = u16::from(direction == "reverse");
        let local = local
            .parse::<u16>()
            .ok()
            .filter(|port| *port >= lowest)
            .ok_or_else(|| usage(format!("a local port is a number from {lowest} to 65535")))?;
        call.insert("localPort".into(), json!(local));
    }
    Ok(call)
}

/// What a person reads instead of the JSON of `device_files` and `device_ports`.
fn channel_text(text: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    let port = |rule: &Value, key: &str| rule[key].as_u64().unwrap_or_default();
    let rule = |rule: &Value| {
        let (device, local) = (port(rule, "devicePort"), port(rule, "localPort"));
        if rule["direction"] == "reverse" {
            format!("localhost:{device} on the device leads to localhost:{local} on this computer")
        } else {
            format!("localhost:{local} on this computer leads to localhost:{device} on the device")
        }
    };
    let entry = |entry: &Value| {
        format!(
            "{} ({}, {} bytes)",
            clean(entry["name"].as_str().unwrap_or("-")),
            entry["kind"].as_str().unwrap_or("file"),
            entry["size"].as_u64().unwrap_or_default()
        )
    };
    if let Some(entries) = value["entries"].as_array() {
        let mut lines = entries.iter().map(entry).collect::<Vec<_>>();
        lines.push(format!(
            "{} entries, {} bytes in all",
            entries.len(),
            value["usedBytes"].as_u64().unwrap_or_default()
        ));
        return lines.join("\n");
    }
    if let Some(rules) = value["rules"].as_array() {
        if rules.is_empty() {
            return "No port rules.".into();
        }
        let line = |row: &Value| {
            let state = if row["open"] == true {
                "open  "
            } else {
                "ended "
            };
            let note = row["note"].as_str().map(clean);
            let note = note.map(|note| format!(": {note}")).unwrap_or_default();
            format!("{state}{}{note}", rule(row))
        };
        return rules.iter().map(line).collect::<Vec<_>>().join("\n");
    }
    if value["rule"].is_object() {
        return format!("{}.", rule(&value["rule"]));
    }
    if value["entry"].is_object() {
        return format!("Copied {}.", entry(&value["entry"]));
    }
    if let Some(size) = value["size"].as_u64() {
        return format!("Copied {size} bytes.");
    }
    if value["closed"] == true {
        "Closed.".into()
    } else {
        "Done.".into()
    }
}

fn coordinate(text: &str) -> Result<f64, Problem> {
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| usage("coordinates are numbers of points, 0 or more"))
}

fn point(text: &str) -> Result<(f64, f64), Problem> {
    let (x, y) = text
        .split_once(',')
        .ok_or_else(|| usage("write a point as X,Y"))?;
    Ok((coordinate(x.trim())?, coordinate(y.trim())?))
}

fn build_id(text: &str) -> Result<u64, Problem> {
    text.parse::<u64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| usage("a build ID is a positive number from tether-fleet builds list"))
}

fn read_flow(file: &str) -> Result<String, Problem> {
    if !(file.ends_with(".yaml") || file.ends_with(".yml")) {
        return Err(usage("device flow takes a .yaml or .yml file"));
    }
    let mut text = String::new();
    std::fs::File::open(file)
        .and_then(|handle| handle.take(MAX_FLOW + 1).read_to_string(&mut text))
        .map_err(|_| usage(format!("Cannot read {file} as UTF-8 text.")))?;
    if text.len() as u64 > MAX_FLOW {
        return Err(usage("A flow file can be at most 1 MiB."));
    }
    Ok(text)
}

fn refuse_existing(file: &str, force: bool) -> Result<(), Problem> {
    if !force && std::fs::symlink_metadata(file).is_ok() {
        return Err(usage(format!("{file} exists. Pass --force to replace it.")));
    }
    Ok(())
}

/// Writes a picture or a video for the user, with the permissions their umask gives a new file.
fn write_new(file: &str, content: &mut dyn Read, force: bool) -> Result<(), Problem> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if force {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    options
        .open(file)
        .and_then(|mut handle| std::io::copy(content, &mut handle).map(drop))
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                usage(format!("{file} exists. Pass --force to replace it."))
            } else {
                failed(format!("Cannot write {file}."))
            }
        })
}

/// Moves the video the holder saved in its temporary folder to where the user asked.
fn keep_recording(text: Option<&str>, file: &str, force: bool) -> Result<String, Problem> {
    let invalid = || failed("The holder did not return a video.");
    let report: Value = text
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(invalid)?;
    let path = Path::new(report["path"].as_str().ok_or_else(invalid)?);
    let owned = std::fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.uid() == rustix::process::geteuid().as_raw());
    if !owned {
        return Err(invalid());
    }
    // The video exists only once, so a failure says where it is.
    let kept = |problem: Problem| {
        let message = format!("{problem} The video is still at {}.", path.display());
        problem.with_message(message)
    };
    refuse_existing(file, force).map_err(kept)?;
    // Copied, not moved: the holder's temporary file is the owner's alone, and the video gets the
    // permissions of any new file.
    let mut video = std::fs::File::open(path).map_err(|_| invalid())?;
    if force {
        let _ = std::fs::remove_file(file);
    }
    write_new(file, &mut video, force).map_err(kept)?;
    let _ = std::fs::remove_file(path);
    let limited = if report["limited"] == true {
        " It reached the length limit and was cut short."
    } else {
        ""
    };
    Ok(format!(
        "Saved {file} ({} bytes).{limited}",
        report["bytes"].as_u64().unwrap_or_default()
    ))
}

// MARK: connect

fn connect(
    parsed: &Parsed,
    rest: &[&str],
    token: Option<&str>,
    origin: &dyn Fn(Option<&str>) -> Result<String, String>,
    store: &Store,
) -> Outcome {
    only(
        parsed,
        &[
            "token-file",
            "session",
            "revision",
            "device",
            "platform",
            "kind",
            "model",
            "min-os",
            "max-os",
            "capabilities",
            "tag",
            "require",
            "booking",
            "wait",
            "boot",
            "lease-seconds",
            "max-lease-seconds",
            "run",
            "meta",
            "keep",
            "idle",
            "bind-pid",
            "physical",
            "allow-screenshots",
            "allow-installs",
            "allow-clear-state",
            "allow-recordings",
            "allow-files",
            "allow-ports",
            "share-live",
            "live-grid",
            "share-verified-flows",
            "typing",
        ],
        "connect",
    )?;
    let name = match rest {
        [name] => (*name).to_owned(),
        [] => std::env::var(NAME_VARIABLE)
            .ok()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                usage("device connect needs a NAME, a short local label for this hold")
            })?,
        _ => return Err(usage("device connect takes one NAME")),
    };
    if !valid_name(&name) {
        return Err(usage(name_rule()));
    }
    store.socket(&name).map_err(usage)?;
    // A machine that connects a name per job keeps only a day of ended sessions.
    store.prune(PRUNE_AFTER);
    if store.alive(&name) {
        return Err(usage(format!(
            "{name} is already held or connecting on this machine. Run tether-fleet device disconnect {name} first, or choose another NAME."
        )));
    }
    let Some(token) = token.filter(|token| !token.trim().is_empty()) else {
        return Err(usage("Set TETHER_HUB_API_TOKEN to a device control token."));
    };
    let permissions = permissions(parsed)?;
    let physical = parsed.has("physical");
    if physical {
        for option in PHYSICAL_REFUSES {
            if parsed.value(option).is_some() || parsed.has(option) {
                return Err(usage(format!(
                    "--{option} does not apply with --physical: {}",
                    match *option {
                        "booking" | "run" | "keep" | "max-lease-seconds" =>
                            "the hub books virtual devices only",
                        "kind" => "it already chooses real phones",
                        _ => "a lab phone does not allow it",
                    }
                )));
            }
        }
    }
    let lease = number(parsed, "lease-seconds", 1..=LONGEST_LEASE)?;
    let max = number(parsed, "max-lease-seconds", 1..=LONGEST_LEASE)?;
    if let (Some(max), Some(lease)) = (max, lease)
        && max < lease
    {
        return Err(usage(
            "--max-lease-seconds must be at least --lease-seconds",
        ));
    }
    let keep = parsed.has("keep");
    if keep && max.is_some() && max == lease {
        return Err(usage(
            "--keep needs a --max-lease-seconds above --lease-seconds",
        ));
    }
    let asked_wait = number(parsed, "wait", 0..=LONGEST_WAIT_SECONDS)?;
    let idle = number(parsed, "idle", 1..=86_400)?;
    let bind_pid = match parsed.value("bind-pid") {
        None => None,
        Some(text) => {
            let pid = text
                .parse::<u32>()
                .ok()
                .filter(|pid| *pid > 1 && *pid <= i32::MAX as u32)
                .ok_or_else(|| usage("--bind-pid needs a process number"))?;
            let started =
                process_start(pid).ok_or_else(|| usage(format!("No process {pid} is running.")))?;
            Some((pid, started))
        }
    };
    if let Some(run) = parsed.value("run")
        && tether_hub_link::dial::booking_timestamp(run).is_none()
    {
        return Err(usage("Use a run ID from bookings new-id."));
    }
    let metadata = crate::flow::meta(parsed).map_err(usage)?;
    let origin = origin(parsed.value("hub")).map_err(usage)?;
    let mut client = HttpClient::hub(&origin, "--hub", Some(token)).map_err(usage)?;
    if physical {
        client = client.with_real_devices();
    }
    let (target, mut booking_id, existing) = if let Some(booking) = parsed.value("booking") {
        let (Some(session), Some(revision)) = (parsed.value("session"), parsed.value("revision"))
        else {
            return Err(usage(
                "--booking needs --session and --revision, as the booking was made",
            ));
        };
        for option in [
            "device",
            "platform",
            "kind",
            "model",
            "min-os",
            "max-os",
            "capabilities",
            "tag",
            "require",
            "wait",
            "lease-seconds",
            "max-lease-seconds",
            "run",
            "meta",
            "keep",
        ] {
            if parsed.value(option).is_some() || parsed.has(option) {
                return Err(usage(format!(
                    "--{option} does not apply with --booking; the booking already fixed it"
                )));
            }
        }
        if tether_hub_link::dial::booking_timestamp(booking).is_none() {
            return Err(usage("Use a booking ID from bookings new-id."));
        }
        // The booking names the device already. Its listing adds the Mac's idle limit and the
        // names to show, and is not needed to attach.
        let mut target = crate::library::list(&client, "devices", &Map::new())
            .ok()
            .and_then(|page| {
                page["items"]
                    .as_array()?
                    .iter()
                    .find(|row| row["sessionId"] == session)
                    .cloned()
            })
            .unwrap_or_else(|| json!({"sessionId":session}));
        target["revision"] = json!(revision);
        (target, Some(booking.to_owned()), true)
    } else {
        (
            select(&client, parsed, asked_wait)?,
            (!physical).then(crate::library::booking_id),
            false,
        )
    };
    let wait = queue_wait(asked_wait, &target);
    let ceiling = target["maxLeaseSeconds"].as_u64().unwrap_or(USUAL_CEILING);
    let (lease, max) = lengths(lease, max, keep, physical, ceiling)?;
    let mut config = Config {
        name: name.clone(),
        origin,
        session_id: String::new(),
        revision: String::new(),
        booking_id: booking_id.clone(),
        existing_booking: existing,
        run_id: parsed.value("run").map(str::to_owned),
        metadata,
        lease_seconds: lease,
        usual_lease_seconds: LEASE_SECONDS.min(ceiling).min(max.unwrap_or(LEASE_SECONDS)),
        max_lease_seconds: max,
        wait_seconds: wait,
        boot: parsed.has("boot"),
        keep,
        idle_seconds: idle,
        idle_limit_seconds: None,
        start_seconds: None,
        bind_pid,
        permissions,
        typing: match parsed.value("typing") {
            None | Some("auto") => None,
            Some(route @ ("direct" | "keys")) => Some(route.to_owned()),
            Some(_) => return Err(usage("Use --typing auto, direct or keys.")),
        },
        device: None,
        platform: None,
        host: None,
        host_system: None,
    };
    aim(&mut config, &target);
    if !crate::fleet_mcp::devices::valid_session(&config.session_id) {
        return Err(usage("Check the session ID and revision."));
    }
    // Asked for one device by its session, or for a phone, the request ends with that device.
    let any_will_do = parsed.value("session").is_none() && !physical;
    let deadline = Instant::now() + Duration::from_secs(wait);
    let mut started = start_holder(&config, token);
    while any_will_do
        && let Err(problem) = &started
        && went_away(problem)
        && Instant::now() < deadline
    {
        eprintln!("The device this request waited for is gone. Waiting for another one.");
        let (target, left) = another(&client, parsed, deadline)?;
        aim(&mut config, &target);
        config.wait_seconds = left;
        booking_id = Some(crate::library::booking_id());
        config.booking_id.clone_from(&booking_id);
        started = start_holder(&config, token);
    }
    let ready = started.map_err(|problem| {
        let recover = match &booking_id {
            Some(id) if !existing => {
                format!(" Booking {id} was cancelled if the hub made it.")
            }
            _ => String::new(),
        };
        let message = format!("{problem}{recover}");
        problem.with_message(message)
    })?;
    let record: Record = serde_json::from_value(ready.clone()).unwrap_or_default();
    if record.metadata_ignored {
        eprintln!("{}", tether_hub_link::metadata::IGNORED_NOTE);
    }
    if parsed.has("json") {
        println!("{}", summary(&record));
        return Ok(exit::OK);
    }
    let device = record.device.as_deref().unwrap_or("a device");
    let platform = record
        .platform
        .as_deref()
        .map(|p| format!(" ({p})"))
        .unwrap_or_default();
    let host = record
        .host
        .as_deref()
        .map(|h| format!(" on {h}"))
        .unwrap_or_default();
    println!("Holding {device}{platform}{host} as {name}.");
    match &booking_id {
        Some(booking) => println!("  session {}  booking {booking}", config.session_id),
        None => println!("  session {}  lab phone", config.session_id),
    }
    if let Some(left) = time_left(&record) {
        let renew = match (record.keep, record.max_lease_seconds) {
            (true, Some(max)) => format!("; renewed up to {max}s in total"),
            _ => String::new(),
        };
        println!("  {} left{renew}", duration(left));
    }
    if let Some(queue) = record.queue_ms.filter(|queue| *queue > 0) {
        println!("  queued {queue} ms");
    }
    if !record.permissions.is_empty() {
        println!("  allowed {}", record.permissions.join(", "));
    }
    println!("Run tether-fleet device disconnect {name} when you are done.");
    Ok(exit::OK)
}

/// What a lab phone's hold cannot have (docs/fleet-lab-phones.md): a booking, and the actions the
/// Mac refuses on a real phone.
const PHYSICAL_REFUSES: &[&str] = &[
    "booking",
    "run",
    "keep",
    "max-lease-seconds",
    "kind",
    "boot",
    "allow-installs",
    "allow-clear-state",
    "allow-files",
    "allow-ports",
    "share-verified-flows",
];

/// The length and the total to ask for. `ceiling` is the longest hold the device's listing names.
/// A length nobody gave stays with the hub, except for a lab phone: the hub does not count its
/// time, so this program does.
fn lengths(
    lease: Option<u64>,
    max: Option<u64>,
    keep: bool,
    physical: bool,
    ceiling: u64,
) -> Result<(Option<u64>, Option<u64>), Problem> {
    if physical {
        if lease.is_some_and(|lease| lease > ceiling) {
            return Err(Problem::new(
                Code::LeaseTooLong,
                format!(
                    "This hub lends a device for {ceiling} seconds at most. Ask for a shorter --lease-seconds."
                ),
            ));
        }
        return Ok((Some(lease.unwrap_or(ceiling)), None));
    }
    let max = match max {
        // Never below the length asked for, which the hub then judges itself.
        None if keep => Some(ceiling.max(lease.unwrap_or(0))),
        max => max,
    };
    Ok((lease, max))
}

/// Whether a listed device is an enrolled lab phone. A hub from before lab phones ignores the
/// request for them and lists its virtual devices.
pub(super) fn lab_phone(row: &Value) -> bool {
    row["kind"] == "physical" && row["lab"].is_object()
}

fn permissions(parsed: &Parsed) -> Result<Permissions, Problem> {
    let permissions = Permissions {
        files: spec::FleetDeviceAccess::folder(parsed).map_err(usage)?,
        ports: parsed.has("allow-ports"),
        screenshots: parsed.has("allow-screenshots"),
        installs: parsed.has("allow-installs"),
        clear_state: parsed.has("allow-clear-state"),
        recordings: parsed.has("allow-recordings"),
        share_live: parsed.has("share-live"),
        live_grid: parsed.has("live-grid"),
        share_verified_flows: parsed.has("share-verified-flows"),
    };
    if permissions.live_grid && !permissions.share_live {
        return Err(usage("--live-grid needs --share-live"));
    }
    if permissions.share_verified_flows && !(permissions.share_live && permissions.clear_state) {
        return Err(usage(
            "--share-verified-flows needs --share-live and --allow-clear-state",
        ));
    }
    Ok(permissions)
}

/// Names the device of a listing in what the holder is asked for.
fn aim(config: &mut Config, target: &Value) {
    let text = |key: &str| target[key].as_str().map(clean);
    config.session_id = target["sessionId"].as_str().unwrap_or_default().to_owned();
    config.revision = target["revision"].as_str().unwrap_or_default().to_owned();
    config.idle_limit_seconds = target["idleTimeoutSeconds"].as_u64();
    config.start_seconds = target["startSeconds"].as_u64();
    config.device = text("displayName").or_else(|| text("name"));
    config.platform = text("platform").map(|platform| match target["osVersion"].as_str() {
        Some(os) => format!("{platform} {}", clean(os)),
        None => platform,
    });
    config.host = text("host");
    config.host_system = text("hostSystem");
}

/// Whether a request ended because its device or the device's Mac left. A single-use device
/// always does when its holder releases it.
fn went_away(problem: &Problem) -> bool {
    problem.is(Code::StaleRevision) || problem.is(Code::HostOffline)
}

/// The next device for a request whose device went away, and the seconds it may still wait. The
/// one that follows a single-use device is listed only once it has started.
fn another(
    client: &HttpClient,
    parsed: &Parsed,
    deadline: Instant,
) -> Result<(Value, u64), Problem> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now()).as_secs();
        if left == 0 {
            return Err(Problem::new(
                Code::QueueExpired,
                "No device was free in time.",
            ));
        }
        // The hub may still list the device that went away for a moment.
        std::thread::sleep(Duration::from_secs(1));
        match select(client, parsed, Some(left)) {
            Err(problem) if problem.is(Code::NoSuchDevice) => {}
            found => return found.map(|target| (target, left)),
        }
    }
}

/// How long to queue for the device of `row`: what `--wait` says, else what its hub has a
/// request that names no wait queue for.
fn queue_wait(asked: Option<u64>, row: &Value) -> u64 {
    asked
        .or_else(|| row["queueWaitSeconds"].as_u64())
        .unwrap_or(crate::defaults::BUSY_WAIT_SECONDS)
}

/// Chooses one device the way `flow run` does: the filters must match, a pin must not be
/// redirected, and a free booted device comes first. A busy one only with a wait.
fn select(client: &HttpClient, parsed: &Parsed, asked_wait: Option<u64>) -> Result<Value, Problem> {
    let mut filters = Map::new();
    for (option, key) in [
        ("platform", "platform"),
        ("kind", "kind"),
        ("model", "model"),
        ("min-os", "minOs"),
        ("max-os", "maxOs"),
        ("capabilities", "capabilities"),
        ("tag", "tag"),
    ] {
        if let Some(value) = parsed.value(option) {
            filters.insert(key.into(), json!(value));
        }
    }
    let session = parsed.value("session");
    if parsed.value("revision").is_some() && session.is_none() {
        return Err(usage("--revision needs --session"));
    }
    let physical = parsed.has("physical");
    let reach = |problem: Problem| {
        if physical && problem.status == Some(403) {
            return problem.with_message(
                "This hub lends your token no lab phones (HTTP 403). Ask the hub's operator to add the phone to your token's pool.",
            );
        }
        problem
    };
    let page = crate::library::list(client, "devices", &filters).map_err(reach)?;
    let listed = page["items"].as_array().map_or(&[][..], Vec::as_slice);
    if physical && !listed.iter().all(lab_phone) {
        return Err(Problem::new(
            Code::HubTooOld,
            "This hub does not lend lab phones. Update the hub, or connect without --physical.",
        ));
    }
    let fit = match parsed.value("require") {
        None => None,
        Some(require) => {
            let mut explain = filters.clone();
            explain.insert("require".into(), json!(require));
            let report = crate::library::explain(client, &explain).map_err(reach)?;
            Some(
                report["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| matches!(item["status"].as_str(), Some("ready" | "busy")))
                    .filter_map(|item| item["sessionId"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>(),
            )
        }
    };
    let mut candidates = listed
        .iter()
        .filter(|row| {
            let pinned = session.is_some_and(|id| row["sessionId"] == id);
            (session.is_none() || pinned)
                && parsed
                    .value("device")
                    .is_none_or(|name| row["name"] == name || row["displayName"] == name)
                && (pinned || row["hidden"] != true)
                && row["revision"].as_str().is_some_and(|rev| !rev.is_empty())
                // A phone that is being cleaned is worth waiting for.
                && (matches!(row["state"].as_str(), Some("booted" | "shutdown"))
                    || row["lab"]["state"] == "cleaning")
                && fit
                    .as_ref()
                    .is_none_or(|fit| fit.iter().any(|id| row["sessionId"] == id.as_str()))
        })
        .cloned()
        .collect::<Vec<_>>();
    if let (Some(_), Some(revision), Some(row)) =
        (session, parsed.value("revision"), candidates.first())
        && row["revision"] != revision
    {
        return Err(Problem::new(
            Code::StaleRevision,
            "The device's discovery revision changed. List devices again and pass the new --revision.",
        ));
    }
    if parsed.value("device").is_some() && candidates.len() > 1 {
        return Err(usage(
            "Several fleet devices have that name. Use --session.",
        ));
    }
    let busy = |row: &Value| row["busy"] == true || row["hostOverLimit"] == true;
    candidates.sort_by_key(|row| {
        (
            busy(row),
            row["state"] != "booted",
            row["displayName"]
                .as_str()
                .or(row["name"].as_str())
                .unwrap_or_default()
                .to_owned(),
        )
    });
    let Some(best) = candidates.into_iter().next() else {
        return Err(Problem::new(
            Code::NoSuchDevice,
            if physical {
                "No matching lab phone. Check the selection, your token's pool, and that the phone is connected and unlocked."
            } else {
                "No matching fleet device. Check the platform, state and selection with tether-fleet devices."
            },
        ));
    };
    if busy(&best) && queue_wait(asked_wait, &best) == 0 {
        return Err(Problem::new(
            Code::DeviceBusy,
            "Every matching device is busy. Pass --wait SECONDS to queue for one.",
        ));
    }
    Ok(best)
}

/// Starts the holder with the token in its environment and the request on standard input, and
/// waits for its one-line answer.
fn start_holder(config: &Config, token: &str) -> Result<Value, Problem> {
    let program = std::env::current_exe()
        .map_err(|_| usage("Cannot find this program to start the holder."))?;
    let mut command = Command::new(program);
    command.args(["device", "__hold"]);
    // A token from a file is read from there again, so that the holder can follow a replaced one.
    match crate::token::file_of(token) {
        Some(file) => command
            .env(crate::token::FILE_VARIABLE, file)
            .env_remove(crate::token::VARIABLE),
        None => command
            .env(crate::token::VARIABLE, token)
            .env_remove(crate::token::FILE_VARIABLE),
    };
    let mut child = command
        .env_remove("TETHER_HUB_RUN_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .current_dir("/")
        .spawn()
        .map_err(|_| usage("Cannot start the holder."))?;
    let request = serde_json::to_vec(config).unwrap_or_default();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&request);
    }
    let mut line = String::new();
    let read = child
        .stdout
        .take()
        .map(|stdout| BufReader::new(stdout.take(64 * 1024)).read_line(&mut line));
    let answer = match read {
        Some(Ok(_)) => serde_json::from_str::<Value>(&line).ok(),
        _ => None,
    };
    let Some(answer) = answer else {
        let _ = child.try_wait();
        return Err(Problem::new(
            Code::HoldEnded,
            "The holder stopped before the device was held.",
        ));
    };
    if answer["ok"] != true {
        let _ = child.wait();
        return Err(
            Problem::read(&answer["problem"]).unwrap_or_else(|| failed("The device was not held."))
        );
    }
    // The holder runs on. Its process is reaped by the system when it ends.
    drop(child);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Parsed {
        let args = words
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>();
        spec::parse(&args, &OPTIONS.iter().collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn options_are_checked_per_command() {
        assert!(
            only(
                &parse(&["device", "tap", "Save", "--clear"]),
                &["name", "id"],
                "tap"
            )
            .is_err()
        );
        assert!(
            only(
                &parse(&["device", "tap", "Save", "--json"]),
                &["name"],
                "tap"
            )
            .is_ok()
        );
        let waits = 0..=LONGEST_WAIT_SECONDS;
        assert!(number(&parse(&["--wait", "3601"]), "wait", waits.clone()).is_err());
        assert_eq!(
            number(&parse(&["--wait", "900"]), "wait", waits).unwrap(),
            Some(900)
        );
        let plain = json!({});
        let waiting = json!({"queueWaitSeconds":120});
        assert_eq!(queue_wait(None, &plain), 0);
        assert_eq!(queue_wait(None, &waiting), 120);
        assert_eq!(queue_wait(Some(0), &waiting), 0);
        assert_eq!(queue_wait(Some(30), &waiting), 30);
        assert!(permissions(&parse(&["--live-grid"])).is_err());
        assert!(permissions(&parse(&["--share-verified-flows", "--share-live"])).is_err());
        assert_eq!(point("10, 20.5").unwrap(), (10.0, 20.5));
        assert!(point("10").is_err());
        assert!(build_id("0").is_err());
    }

    #[test]
    fn lengths_are_the_hubs_unless_asked_for_and_a_lab_phone_is_counted_here() {
        let get =
            |lease, max, keep, physical, ceiling| lengths(lease, max, keep, physical, ceiling).ok();
        assert_eq!(get(None, None, false, false, 3600), Some((None, None)));
        // --keep alone renews up to what the hub lists for the device.
        let long = LONGEST_LEASE;
        assert_eq!(get(None, None, true, false, long), Some((None, Some(long))));
        assert_eq!(
            get(Some(7200), None, true, false, 3600),
            Some((Some(7200), Some(7200)))
        );
        assert_eq!(get(None, None, false, true, 900), Some((Some(900), None)));
        assert_eq!(
            get(Some(60), None, false, true, 900),
            Some((Some(60), None))
        );
        assert_eq!(get(Some(901), None, false, true, 900), None);
        assert!(!lab_phone(&json!({"kind":"simulator","lab":{}})));
        assert!(!lab_phone(&json!({"kind":"physical"})));
        assert!(lab_phone(
            &json!({"kind":"physical","lab":{"state":"ready"}})
        ));
    }

    #[test]
    fn ports_are_read_with_the_listening_one_first() {
        let read = |direction: &str, ports: &str, close| {
            rule_arguments(direction, ports, close)
                .ok()
                .map(Value::Object)
        };
        assert_eq!(
            read("reverse", "8081", false),
            Some(json!({"action":"reverse","devicePort":8081}))
        );
        assert_eq!(
            read("reverse", "8081:3000", false),
            Some(json!({"action":"reverse","devicePort":8081,"localPort":3000}))
        );
        assert_eq!(
            read("forward", "3000:8081", false),
            Some(json!({"action":"forward","devicePort":8081,"localPort":3000}))
        );
        assert_eq!(
            read("forward", "0:8081", false),
            Some(json!({"action":"forward","devicePort":8081,"localPort":0}))
        );
        assert_eq!(
            read("forward", "8081", true),
            Some(json!({"action":"close","direction":"forward","devicePort":8081}))
        );
        for (direction, ports, close) in [
            ("reverse", "8081:0", false),
            ("reverse", "80", false),
            ("forward", "8081:80", false),
            ("forward", "3000:8081", true),
            ("forward", "example.com:8081", false),
            ("forward", "1:2:3", false),
        ] {
            assert!(rule_arguments(direction, ports, close).is_err(), "{ports}");
        }
    }

    #[test]
    fn a_file_command_names_absolute_local_paths_and_checks_its_words() {
        let read = |words: &[&str], force| files_arguments(words, force).ok().map(Value::Object);
        let here = std::env::current_dir().unwrap();
        let path = here.join("seed.json");
        assert_eq!(
            read(&["put", "seed.json"], false),
            Some(json!({"action":"put","path":path,"name":"seed.json"}))
        );
        assert_eq!(
            read(&["get", "log", "seed.json"], true),
            Some(json!({"action":"get","path":path,"name":"log","replace":true}))
        );
        assert_eq!(
            read(&["pull-app", "com.example.app", "Documents/a", "a"], false),
            Some(
                json!({"action":"pull_app","app":"com.example.app","path":"Documents/a","name":"a"})
            )
        );
        assert!(read(&["delete", "a"], true).is_none());
        assert!(read(&["put"], false).is_none());
        assert!(read(&[], false).is_none());
    }

    #[test]
    fn port_rules_and_entries_are_shown_as_sentences() {
        let rule = json!({"direction":"reverse","devicePort":8081,"localPort":3000,"open":false,"note":"Why."});
        assert_eq!(
            channel_text(&json!({"rules":[rule]}).to_string()),
            "ended localhost:8081 on the device leads to localhost:3000 on this computer: Why."
        );
        assert_eq!(channel_text(r#"{"rules":[]}"#), "No port rules.");
        assert_eq!(
            channel_text(r#"{"entries":[{"name":"a","kind":"file","size":3}],"usedBytes":3}"#),
            "a (file, 3 bytes)\n1 entries, 3 bytes in all"
        );
        assert_eq!(channel_text("plain"), "plain");
    }

    #[test]
    fn a_video_that_cannot_be_moved_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("recording.mp4");
        std::fs::write(&video, b"video").unwrap();
        let report = serde_json::json!({ "path": video }).to_string();
        let missing = dir.path().join("missing/out.mp4");
        let problem = keep_recording(Some(&report), missing.to_str().unwrap(), false).unwrap_err();
        assert!(
            problem.message().contains(video.to_str().unwrap()),
            "{problem}"
        );
        assert_eq!(std::fs::read(&video).unwrap(), b"video");
    }

    #[test]
    fn a_saved_video_gets_the_permissions_of_any_new_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let video = dir.path().join("recording.mp4");
        std::fs::write(&video, b"video").unwrap();
        std::fs::set_permissions(&video, std::fs::Permissions::from_mode(0o600)).unwrap();
        let usual = dir.path().join("usual");
        std::fs::File::create(&usual).unwrap();
        let saved = dir.path().join("out.mp4");
        let report = serde_json::json!({ "path": video }).to_string();
        keep_recording(Some(&report), saved.to_str().unwrap(), false).unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"video");
        assert_eq!(mode(&saved), mode(&usual));
        assert!(!video.exists());
    }

    #[test]
    fn a_signal_goes_only_to_the_holder_the_record_names() {
        // This test's own number: a signal here would end the test run.
        let mut record = Record {
            name: "phone".into(),
            pid: std::process::id(),
            ..Record::default()
        };
        let older = stop_connecting(&record).unwrap_err();
        assert!(older.message().contains("no signal was sent"), "{older}");
        record.pid_started = process_start(record.pid).map(|started| started + 1);
        assert!(record.pid_started.is_some());
        let other = stop_connecting(&record).unwrap_err();
        assert!(other.message().contains("no signal was sent"), "{other}");
    }

    #[test]
    fn a_screenshot_never_replaces_a_file_unless_asked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("screen.png");
        let file = file.to_str().unwrap();
        write_new(file, &mut &b"one"[..], false).unwrap();
        assert!(refuse_existing(file, false).is_err());
        assert!(write_new(file, &mut &b"two"[..], false).is_err());
        assert_eq!(std::fs::read(file).unwrap(), b"one");
        write_new(file, &mut &b"two"[..], true).unwrap();
        assert_eq!(std::fs::read(file).unwrap(), b"two");
    }
}
