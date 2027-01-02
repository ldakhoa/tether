//! The `tether-fleet device` commands. `connect` starts a holder; every other command reads the
//! session records or sends one call to the holder's socket and prints its answer.

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use tether_hub_link::agent::SAVE_BASELINE;
use tether_hub_link::baseline::valid_digest;
use tether_hub_link::choice::Match;
use tether_hub_link::dial::LONGEST_WAIT_SECONDS;
use tether_hub_link::refusal::Code;
use tether_hub_link::system::HostSystem;

use super::holder::{Config, Permissions, USUAL_CEILING, process_alive, process_start};
use super::store::{Record, Store, name_rule, now, valid_name};
use super::wire::{Answer, Call, exchange};
use super::{VERSION, exit};
use crate::caller;
use crate::choosing;
use crate::defaults::LEASE_SECONDS;
use crate::http_client::HttpClient;
use crate::lease_channel::hosts::destination;
use crate::problem::{Problem, printable, wants_json};
use crate::spec::{self, Opt, Parsed};
use crate::token::Given;

/// The variable that names the session a command acts on.
pub const NAME_VARIABLE: &str = "TETHER_FLEET_DEVICE";
/// The longest booking any hub can be set to (`lease-max`); each hub refuses above its own.
pub(super) const LONGEST_LEASE: u64 = 43_200;
const MAX_FLOW: u64 = 1024 * 1024;
/// Ended sessions older than this are removed when connecting.
pub(super) const PRUNE_AFTER: i64 = 86_400;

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
    crate::flow::POOL,
    crate::choosing::OS_VERSION,
    crate::choosing::FORM,
    crate::choosing::IMAGE,
    crate::choosing::IMAGE_TAG,
    crate::choosing::BASELINE,
    crate::choosing::CREATE,
    crate::choosing::ALLOW_DOWNLOAD,
    Opt::value(
        "require",
        "key=value,...",
        "Require these traits at booking. Not available for a direct claim of a lab phone.",
    ),
    Opt::value(
        "service-tier",
        "stock|lean|slim",
        "Start the device with this service tier once it is held (iOS/iPadOS 18.5+). One that runs in another tier restarts.",
    ),
    Opt::value(
        "service-keep",
        "features",
        "Keep features such as push,photos with --service-tier lean or slim.",
    ),
    Opt::value(
        "service-except",
        "features",
        "Turn off these features too with --service-tier lean or slim. Not with --service-keep.",
    ),
    crate::choosing::RETENTION,
    // Booking.
    Opt::value(
        "booking",
        "id",
        "Attach an existing reservation, waiting as long as it still queues.",
    ),
    Opt::value(
        "wait",
        "seconds",
        "Queue up to 0–3600 seconds for a busy device, if the hub allows it (default: the hub's queue-wait, else 0). With save-baseline: how long to wait until the device is saved (default 1200).",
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
        "Group the booking under a run ID from bookings new-id. Else TETHER_FLEET_RUN, or in CI one made from the service's IDs.",
    ),
    crate::caller::NO_RUN,
    crate::caller::AGENT_LABEL,
    crate::flow::META,
    crate::choosing::BOOKING_META,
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
    Opt::flag(
        "allow-private-downloads",
        "Let --url and --install-url reach this computer and private networks.",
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
    Opt::value(
        "allow-hosts",
        "HOST[:PORT],…",
        "With --allow-ports: hosts beyond this computer that device reverse may lead to, such as api.internal:443 or *.example.com.",
    ),
    Opt::flag(
        "allow-egress",
        "With --allow-ports: allow device egress, for an Android emulator that is deleted with its hold (capability egress).",
    ),
    Opt::flag(
        "allow-device-changes",
        "Allow the commands that read and change apps, permissions, preferences and settings (simulators and emulators).",
    ),
    Opt::flag(
        "allow-logs",
        "Allow device logs, device crashes and device crash. They hold what the device's apps wrote.",
    ),
    Opt::flag(
        "allow-guest-commands",
        "Allow device shell, subject to Mac approval (emulators with --capabilities single_use).",
    ),
    Opt::flag(
        "allow-save-baseline",
        "Allow device save-baseline, where the Mac's workers file and the hub's pool allow it too.",
    ),
    Opt::flag(
        "allow-adb",
        "Allow device adb (single-use Android emulators). adb can install and change anything on the emulator.",
    ),
    crate::fleet_mcp::WATCH_PRIVATE,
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
    Opt::value(
        "label",
        "label",
        "Tap the element with this label. With connect: how the booking shows in lists, up to 80 characters.",
    ),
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
        "install-url",
        "address",
        "With connect: an https address of an .apk, downloaded before the emulator is held and installed on it (--allow-installs).",
    ),
    Opt::value(
        "url",
        "address",
        "With device files put: an https address to download and send instead of a local file.",
    ),
    Opt::value(
        "sha256",
        "digest",
        "The SHA-256 the file of --url or --install-url must have.",
    ),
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
    Opt::flag("yes", "Save the device without a question."),
    Opt::flag("all", "Disconnect every device session."),
    Opt::value(
        "shell",
        "sh|fish|powershell|json",
        "How device env writes the variables. Default sh.",
    ),
];

pub const HELP: &str = "tether-fleet device — hold one Fleet device and act on it, one command at a time

  device connect NAME      [selection] [--wait S] [--boot] [--lease-seconds S] [--keep] [--label TEXT] [--meta KEY=VALUE] [--booking-meta KEY=VALUE] [permissions]
                           Hold a device in the background under a local NAME. The hub chooses
                           one that fits the selection, a booted one first
  device connect NAME --service-tier lean|slim [--service-keep LIST | --service-except LIST]
                           Restart the device with fewer services once it is held
  device connect NAME --platform ios|android --retention none
                           Only a device that is deleted afterwards; nothing of it is kept
  device connect NAME --platform ios --os-version 27.1 --create --allow-download --wait 1200
                           Have a Mac make the device, and install that system first if none has it
  device connect NAME --booking ID
                           Attach a reservation made with bookings create, or one that was
                           handed over, with its secret as the token
  device connect NAME --physical
                           Hold a real lab phone your token's pool names
                           --tag and --require need a hub that books matching phones
                           and cannot be used with a phone named by --session or --device
  device connect NAME --allow-installs --install-url URL [--sha256 DIGEST]
                           Download an .apk here, then hold an emulator and install it, with
                           approval on the Mac (the Mac must allow files of held devices)
  device list              Every device session on this machine
  device status [NAME]     Device, time left, last action and why it ended
  device env [NAME]        Lines that set the held session's variables in a shell, with those of
                           device adb once that is open [--shell sh|fish|powershell|json]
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
  device files put --url URL [NAME] [--sha256 DIGEST]
                           Download here, over https, and send that
  device files push-app NAME APP PATH | pull-app APP PATH NAME
                           Copy into or out of an app's data folder
  device files add-media NAME | install NAME
  device reverse DEVICE_PORT[:LOCAL_PORT]
                           Let apps on the device reach a server on this computer (--allow-ports)
  device reverse DEVICE_PORT:HOST:PORT
                           Or a host this computer reaches (--allow-hosts HOST[:PORT],…)
  device forward [LOCAL_PORT:]DEVICE_PORT
                           Reach a server on the device from this computer (--allow-ports)
  device reverse | forward --close DEVICE_PORT
  device egress on | off   Lead an emulator's web traffic through this computer, to the hosts of
                           --allow-hosts, or to every one it reaches (--allow-ports --allow-egress)
  device ports             The open port rules, and why one ended
  device adb [NAME]        Print the environment that leads adb, Gradle, Maestro or Appium on this
                           computer to a held Android emulator, until the hold ends (--allow-adb):
                           eval \"$(tether-fleet device adb)\"

  Inside a held simulator or emulator (--allow-device-changes); each has its own --help:
  device apps [--system] [--running]
  device foreground
  device uninstall BUNDLE_ID  Also on a held lab phone, with --allow-installs
  device permissions list BUNDLE_ID | grant|revoke|reset SERVICE BUNDLE_ID
  device defaults BUNDLE_ID [get [KEY] | set KEY VALUE | delete KEY]
  device settings [set SETTING VALUE]
  device language fr_CA
  device timezone Asia/Singapore
  device location set LATITUDE,LONGITUDE | route POINT POINT… | clear
  device status-bar clean | set [options] | clear
  device push BUNDLE_ID PAYLOAD.json
  device keychain reset
  device biometric face-id|touch-id enroll|unenroll|match|nonmatch
  device memory-warning
  device sms NUMBER TEXT
  device incoming-call [end] NUMBER
  device logs [--process NAME] [--text TEXT] [--last SECONDS]  (--allow-logs)
  device crashes           Crash reports since the hold began (--allow-logs)
  device crash ID | --latest  (--allow-logs)
  device shell -- COMMAND [ARGUMENT…]
                           One command inside an Android emulator that is deleted with its hold
                           (--capabilities single_use --boot --allow-guest-commands)
  device save-baseline NAME@VERSION [--yes] [--wait S]
                           Save the held disposable device, which ends the hold. Later bookings
                           get copies of it (--allow-save-baseline)

Actions act on --name NAME, else TETHER_FLEET_DEVICE, else the only device session.
One action runs at a time. A command stopped with Control-C leaves its action running:
device status shows its outcome, and device disconnect stops it and releases the device.
Control-C on device shell ends its command, whose exit status is device shell's own.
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
    if let Some(result) = super::inside::run(args) {
        return result.unwrap_or_else(|problem| problem.report("tether-fleet", json));
    }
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
        if !matches!(option.long, "env" | "arg" | "meta" | "booking-meta")
            && parsed.values(option.long).len() > 1
        {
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
            .resolve_for(
                parsed.value("token-file"),
                origin(parsed.value("hub")).ok().as_deref(),
            )
            .map_err(usage)
            .and_then(|token| connect(&parsed, rest, token.as_deref(), origin, &store)),
        "list" => list(&parsed, rest, &store),
        "status" => status(&parsed, rest, &store),
        "env" => environment(&parsed, rest, &store),
        "disconnect" => disconnect(&parsed, rest, &store),
        _ => action(&parsed, verb, rest, &store),
    };
    result.unwrap_or_else(|problem| problem.report("tether-fleet", json))
}

pub(super) type Outcome = Result<i32, Problem>;

pub(super) fn usage(message: impl Into<String>) -> Problem {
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

pub(super) fn number(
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
pub(super) fn resolve(store: &Store, given: Option<&str>) -> Result<String, Problem> {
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
            "No device session. Confirm the intended device and its requirements before connecting.",
        )),
        ([], _) => Err(Problem::new(
            Code::NoSession,
            "No device session is held. Check the ended sessions with tether-fleet device list.",
        )),
        (several, _) => Err(usage(format!(
            "Several device sessions are held ({}). Pass --name NAME or set {NAME_VARIABLE}.",
            several.join(", ")
        ))),
    }
}

fn no_session(name: &str) -> Problem {
    Problem::new(
        Code::NoSession,
        format!(
            "No device session named {name}. Check local names with tether-fleet device list. Reusing a name can select a different device."
        ),
    )
}

fn ended(record: &Record) -> Problem {
    let name = &record.name;
    Problem::new(
        Code::HoldEnded,
        format!(
            "{name} has ended: {} Check tether-fleet device status {name} and verify the same device and requirements before reconnecting.",
            clean(record.reason.as_deref().unwrap_or("no reason recorded."))
        ),
    )
}

fn connecting(name: &str) -> Problem {
    Problem::new(
        Code::SessionBusy,
        format!("{name} is still connecting. Try again when device connect returns."),
    )
}

pub(super) fn time_left(record: &Record) -> Option<i64> {
    (record.state == "held")
        .then_some(record.expires_at?)
        .map(|end| (end - now()).max(0))
}

pub(super) fn duration(seconds: i64) -> String {
    if seconds >= 60 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

/// A short line or a field that came from the hub: no control characters, bounded.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect()
}

pub(super) fn summary(record: &Record) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or_default();
    if record.watch_url.is_some() {
        let allowed = |name| record.permissions.iter().any(|arg| arg == name);
        value["watchAudience"] = json!(if allowed("watch-private") {
            "owner"
        } else if allowed("live-grid") {
            "grid"
        } else {
            "team"
        });
    }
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
    if let Some(run) = &record.run_id {
        println!("  run        {}", clean(run));
    }
    if let Some(agent) = &record.agent_label {
        println!("  agent      {}", clean(agent));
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

/// `device env`: what a shell or script needs to use the held session. Nothing in it grants
/// access: every command still reads the caller's own token.
fn environment(parsed: &Parsed, rest: &[&str], store: &Store) -> Outcome {
    only(parsed, &["name", "shell"], "env")?;
    if rest.len() > 1 || (rest.len() == 1 && parsed.value("name").is_some()) {
        return Err(usage("device env takes one NAME"));
    }
    let shell = match (parsed.value("shell"), parsed.has("json")) {
        (None | Some("json"), true) => Shell::Json,
        (Some(_), true) => return Err(usage("--json and --shell json are the same: give one")),
        (None, false) => Shell::Sh,
        (Some(word), false) => Shell::from_word(word)
            .ok_or_else(|| usage("--shell is sh, fish, powershell or json"))?,
    };
    let name = resolve(store, rest.first().copied().or(parsed.value("name")))?;
    let Some(record) = store.current(&name) else {
        return Err(no_session(&name));
    };
    match record.state.as_str() {
        "held" => {}
        "ended" => return Err(ended(&record)),
        _ => return Err(connecting(&name)),
    }
    let mut variables = variables(&record);
    if let Some(endpoint) = &record.adb {
        if endpoint.answers() {
            variables.extend(endpoint.environment());
        } else if !matches!(shell, Shell::Json) {
            eprintln!(
                "adb for {name} ended before the hold, so its variables are left out. \
                 tether-fleet device adb {name} opens it again."
            );
        }
    }
    print!("{}", shell.write(&variables));
    Ok(exit::OK)
}

pub(super) fn variables(record: &Record) -> Vec<(&'static str, String)> {
    // The record keeps the system's version beside the platform. A script compares this variable
    // with `ios` or `android`, the two words `tether-fleet run` sets it to.
    let platform = record.platform.as_deref().map(|platform| {
        let system = platform.split(' ').next().unwrap_or_default();
        let android = system.eq_ignore_ascii_case("android");
        String::from(if android { "android" } else { "ios" })
    });
    [
        (NAME_VARIABLE, Some(&record.name)),
        ("TETHER_FLEET_SESSION", record.session_id.as_ref()),
        ("TETHER_FLEET_BOOKING", record.booking_id.as_ref()),
        ("TETHER_HUB_URL", record.hub.as_ref()),
        ("TETHER_PLATFORM", platform.as_ref()),
    ]
    .into_iter()
    .filter_map(|(variable, value)| Some((variable, clean(value?))))
    .collect()
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Shell {
    Sh,
    Fish,
    Powershell,
    Json,
}

impl Shell {
    pub(super) fn from_word(word: &str) -> Option<Self> {
        Some(match word {
            "sh" => Self::Sh,
            "fish" => Self::Fish,
            "powershell" => Self::Powershell,
            "json" => Self::Json,
            _ => return None,
        })
    }

    /// One line per variable, with every value quoted so that the shell reads it as text.
    pub(super) fn write(self, variables: &[(&str, String)]) -> String {
        if matches!(self, Self::Json) {
            let object = variables
                .iter()
                .map(|(variable, value)| ((*variable).to_owned(), json!(value)))
                .collect::<Map<_, _>>();
            return format!("{}\n", Value::Object(object));
        }
        variables
            .iter()
            .map(|(variable, value)| match self {
                Self::Sh => format!("export {variable}='{}'\n", value.replace('\'', "'\\''")),
                Self::Fish => format!(
                    "set -gx {variable} '{}'\n",
                    value.replace('\\', "\\\\").replace('\'', "\\'")
                ),
                // PowerShell also ends a single-quoted string at the typographic quotes.
                Self::Powershell | Self::Json => {
                    let mut quoted = String::new();
                    for ch in value.chars() {
                        quoted.push(ch);
                        if matches!(ch, '\'' | '\u{2018}'..='\u{201b}') {
                            quoted.push(ch);
                        }
                    }
                    format!("$env:{variable} = '{quoted}'\n")
                }
            })
            .collect()
    }
}

/// The machine that has the device, for a person.
fn host_noun(record: &Record) -> &'static str {
    match HostSystem::from_word(record.host_system.as_deref()) {
        Some(system) => system.noun(),
        None => "machine",
    }
}

pub(super) fn clock(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|time| time.format("%H:%M:%S UTC").to_string())
        .unwrap_or_default()
}

pub(super) fn disconnect(parsed: &Parsed, rest: &[&str], store: &Store) -> Outcome {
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
                    _ => lost(&name, "disconnect", &Map::new()),
                }
            }
            Err(problem) => {
                // The holder may be ending on its own since the check above.
                if wait_until_free(store, &name, Duration::from_secs(30)) {
                    report(&Answer::done(format!("{name} had already ended.")), json);
                    continue;
                }
                code = code.max(problem.report(crate::command_name(), json));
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
            code = code.max(late.report(crate::command_name(), json));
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

pub(super) fn wait_until_free(store: &Store, name: &str, limit: Duration) -> bool {
    let start = std::time::Instant::now();
    while store.alive(name) {
        if start.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// How long a holder that wrote down its end may take to exit and free its name.
pub(super) const EXIT_WAIT: Duration = Duration::from_secs(5);

/// Whether another holder has the name. One whose record says it ended is about to exit, so it gets
/// up to `limit` to free the name: `device status` may already have shown the hold as ended.
pub(super) fn name_taken(store: &Store, name: &str, limit: Duration) -> bool {
    let start = std::time::Instant::now();
    while store.alive(name) {
        let ending = store
            .read(name)
            .is_some_and(|record| record.state == "ended");
        if !ending || start.elapsed() >= limit {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Sends one call to a holder. A failure before the call reached the holder is an error; a holder
/// that went away after it may have is an answer with the outcome unknown.
pub(super) fn call(
    store: &Store,
    name: &str,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<Answer, Problem> {
    let (mut stream, request) = open(store, name, tool, arguments)?;
    Ok(exchange(&mut stream, &request).unwrap_or_else(|| lost(name, tool, &request.arguments)))
}

pub(super) fn lost(name: &str, tool: &str, arguments: &Map<String, Value>) -> Answer {
    if tool == SAVE_BASELINE {
        // The local name may already refer to a different booking.
        return super::holder::interrupted_save(None);
    }
    let problem = Problem::new(
        Code::OutcomeUnknown,
        format!(
            "The holder of {name} stopped during {}; the outcome is unknown. {}",
            super::holder::label(tool, arguments),
            super::holder::CHECK_OUTCOME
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
    let (mut stream, request) = open(store, name, tool, arguments)?;
    Ok(exchange(&mut stream, &request))
}

/// The holder's socket and the call to send there.
pub(super) fn open(
    store: &Store,
    name: &str,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<(UnixStream, Call), Problem> {
    if !valid_name(name) {
        return Err(usage(name_rule()));
    }
    let Some(record) = store.current(name) else {
        return Err(no_session(name));
    };
    if record.state == "ended" {
        return Err(ended(&record));
    }
    // The socket exists already, but a command must not wait in it and act minutes later.
    if record.state == "connecting" {
        return Err(connecting(name));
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
    let Some(stream) = stream else {
        return match store.current(name) {
            Some(record) if record.state == "ended" => Err(ended(&record)),
            Some(record) if record.state == "connecting" => Err(connecting(name)),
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
    Ok((stream, request))
}

/// Prints an answer: on stdout when it succeeded, on stderr otherwise.
pub(super) fn report(answer: &Answer, json: bool) -> i32 {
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
            eprintln!("{}: {text}", crate::command_name());
        }
    }
    answer.code
}

fn action(parsed: &Parsed, verb: &str, rest: &[&str], store: &Store) -> Outcome {
    let mut arguments = Map::new();
    let mut save: Option<(String, bool)> = None;
    let mut recording: Option<(String, bool)> = None;
    let mut version: Option<String> = None;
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
            allowed.extend(["force", "url", "sha256"]);
            let from = (parsed.value("url"), parsed.value("sha256"));
            arguments = files_arguments(rest, parsed.has("force"), from)?;
            "device_files"
        }
        "ports" => {
            if !rest.is_empty() {
                return Err(usage("device ports takes no arguments"));
            }
            arguments.insert("action".into(), json!("list"));
            "device_ports"
        }
        "adb" => "device_adb",
        "egress" => {
            let action = match rest {
                ["on"] => "egress_on",
                ["off"] => "egress_off",
                _ => return Err(usage("use device egress on, or device egress off")),
            };
            arguments.insert("action".into(), json!(action));
            "device_ports"
        }
        "forward" | "reverse" => {
            allowed.push("close");
            arguments = rule_arguments(verb, &one(rest, "port")?, parsed.has("close"))?;
            "device_ports"
        }
        "save-baseline" => {
            allowed.extend(["yes", "wait"]);
            let id = one(rest, "NAME@VERSION")?;
            tether_hub_link::baseline::version(&id).map_err(usage)?;
            arguments.insert("name".into(), json!(id));
            if let Some(wait) = number(parsed, "wait", 1..=LONGEST_WAIT_SECONDS)? {
                arguments.insert("wait".into(), json!(wait));
            }
            version = Some(id);
            SAVE_BASELINE
        }
        _ => {
            return Err(usage(
                "unknown device command; try tether-fleet device --help",
            ));
        }
    };
    only(parsed, &allowed, verb)?;
    let given = match (verb, rest, parsed.value("name")) {
        ("adb", [name], None) => Some(*name),
        ("adb", [_, ..], _) => return Err(usage("device adb takes one NAME")),
        (_, _, name) => name,
    };
    let name = resolve(store, given)?;
    if let Some(id) = &version {
        let json = parsed.has("json");
        if !agreed(parsed.has("yes"), json)? {
            eprintln!("Nothing was saved, and {name} is still held.");
            return Ok(exit::OK);
        }
        if !json {
            eprintln!(
                "Requesting a save of {name} as {id}. An accepted save ends the hold. Control-C stops waiting for the result."
            );
        }
    }
    let mut answer = call(store, &name, tool, arguments)?;
    let not_saved = (answer.problem.as_ref())
        .is_some_and(|problem| problem["code"] == Code::BaselineSaveFailed.word());
    if version.is_some() && (not_saved || matches!(answer.code, exit::OK | exit::HOLD_ENDED)) {
        // The hold is over, so return when a script can connect the name again.
        wait_until_free(store, &name, Duration::from_secs(30));
    }
    if answer.code == exit::OK {
        if let Some(id) = &version {
            let Some(digest) = saved_digest(id, &answer) else {
                return Ok(report(
                    &super::holder::interrupted_save(None),
                    parsed.has("json"),
                ));
            };
            if !parsed.has("json") {
                answer.text = Some(format!("Saved {id} ({digest})."));
            }
        }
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
        if matches!(tool, "device_files" | "device_ports" | "device_adb") && !parsed.has("json") {
            answer.text = answer.text.as_deref().map(channel_text);
        }
    }
    Ok(report(&answer, parsed.has("json")))
}

/// The file name an address ends in, where it ends in one.
fn file_name_of(address: &str) -> Option<String> {
    let path = address.split(['?', '#']).next()?;
    let (_, rest) = path.split_once("://")?;
    let (_, name) = rest.rsplit_once('/')?;
    Some(name.to_owned()).filter(|name| !name.is_empty())
}

/// Said before every save, because whoever gets a copy can read what is in it.
const SHARED: &str = "Every token whose pool has the saved device can book a copy and read what is inside it: accounts, messages and app data. Save only a device that uses test accounts.";

/// Whether the person, or `--yes`, agrees to save the device. `false` is a no. With `--json`,
/// standard error holds nothing but a failure, so the sentence is part of that one.
fn agreed(yes: bool, json: bool) -> Result<bool, Problem> {
    if json && !yes {
        return Err(usage(format!(
            "{SHARED} Add --yes to save this device without a question."
        )));
    }
    if !json {
        eprintln!("{SHARED}");
    }
    if yes {
        return Ok(true);
    }
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return Err(usage("add --yes to save this device without a question"));
    }
    eprint!("Save it and end the hold? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    (stdin.lock().read_line(&mut answer)).map_err(|_| usage("cannot read the answer"))?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// An older holder can report success without a digest. Check its answer
/// before reporting a saved version to either a person or a script.
fn saved_digest(id: &str, answer: &Answer) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Saved {
        baseline: String,
        digest: String,
    }

    if answer.outcome != "done" || answer.problem.is_some() || answer.image.is_some() {
        return None;
    }
    let saved: Saved = serde_json::from_str(answer.text.as_deref()?).ok()?;
    (saved.baseline == id && valid_digest(&saved.digest)).then_some(saved.digest)
}

/// The `device_files` call of `device files ...`. Local paths are made absolute here, because the
/// holder runs in another folder.
fn files_arguments(
    rest: &[&str],
    replace: bool,
    (url, sha256): (Option<&str>, Option<&str>),
) -> Result<Map<String, Value>, Problem> {
    let local = |path: &str| {
        std::path::absolute(path)
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned))
            .ok_or_else(|| usage("Use a local path that is valid UTF-8."))
    };
    if sha256.is_some() && url.is_none() {
        return Err(usage("--sha256 goes with --url"));
    }
    let mut call = match rest {
        _ if url.is_some() => {
            let url = url.unwrap_or_default();
            let name = match rest {
                ["put"] => file_name_of(url)
                    .ok_or_else(|| usage("name the entry: device files put --url URL NAME"))?,
                ["put", name] => (*name).to_owned(),
                _ => return Err(usage("--url applies to device files put [NAME] only")),
            };
            let mut call = json!({"action":"put","url":url,"name":name});
            if let Some(digest) = sha256 {
                call["sha256"] = json!(digest);
            }
            call
        }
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
    // `8081:api.internal:443`, or an IPv6 address in brackets.
    if let Some(target) = local.filter(|local| direction == "reverse" && local.contains(':')) {
        let (host, port) = destination(target).ok_or_else(|| {
            usage("name the host as HOST:PORT, as in device reverse 8081:api.internal:443")
        })?;
        call.insert("host".into(), json!(format!("{host}:{port}")));
        return Ok(call);
    }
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

/// What a person reads instead of the JSON of `device_files`, `device_ports` and `device_adb`.
fn channel_text(text: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    let port = |rule: &Value, key: &str| rule[key].as_u64().unwrap_or_default();
    let rule = |rule: &Value| {
        let (device, local) = (port(rule, "devicePort"), port(rule, "localPort"));
        if let Some(target) = rule["target"].as_str() {
            let target = clean(target);
            return format!(
                "localhost:{device} on the device leads to {target} through this computer"
            );
        }
        if rule["direction"] == "egress" {
            return "the emulator's web traffic goes through this computer".into();
        }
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
    // Lines a shell can read. The holder made the values: a port, an address and a serial.
    if let Some(variables) = value["environment"].as_object() {
        let line = |(name, value): (&String, &Value)| {
            format!("export {name}={}", value.as_str().unwrap_or_default())
        };
        return variables.iter().map(line).collect::<Vec<_>>().join("\n");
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
            "pool",
            "os-version",
            "form",
            "image",
            "image-tag",
            "baseline",
            "create",
            "allow-download",
            "require",
            "service-tier",
            "service-keep",
            "service-except",
            "retention",
            "label",
            "booking",
            "wait",
            "boot",
            "lease-seconds",
            "max-lease-seconds",
            "run",
            "no-run",
            "agent-label",
            "meta",
            "booking-meta",
            "keep",
            "idle",
            "bind-pid",
            "physical",
            "allow-screenshots",
            "allow-installs",
            "allow-private-downloads",
            "install-url",
            "sha256",
            "allow-clear-state",
            "allow-recordings",
            "allow-files",
            "allow-ports",
            "allow-adb",
            "allow-hosts",
            "allow-egress",
            "allow-device-changes",
            "allow-logs",
            "allow-guest-commands",
            "allow-save-baseline",
            "share-live",
            "watch-private",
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
    if parsed.value("booking").is_some() {
        // The holder uses an empty session for a booking by ID alone. A missing
        // shell variable must never change an explicitly pinned request into one.
        let valid = crate::fleet_mcp::devices::valid_session;
        match (parsed.value("session"), parsed.value("revision")) {
            (None, None) => {}
            (Some(session), Some(revision)) if valid(session) && valid(revision) => {}
            _ => {
                return Err(usage(
                    "With --booking, pass --session and --revision together using the values from the booking.",
                ));
            }
        }
    }
    store.socket(&name).map_err(usage)?;
    // A machine that connects a name per job keeps only a day of ended sessions.
    store.prune(PRUNE_AFTER);
    if name_taken(store, &name, EXIT_WAIT) {
        return Err(usage(format!(
            "{name} is already held or connecting on this machine. Run tether-fleet device disconnect {name} first, or choose another NAME."
        )));
    }
    let Some(token) = token.filter(|token| !token.trim().is_empty()) else {
        return Err(usage("Set TETHER_HUB_API_TOKEN to a device control token."));
    };
    let permissions = permissions(parsed)?;
    let install_url = parsed.value("install-url");
    let install_sha256 = parsed.value("sha256");
    match install_url {
        Some(address) => {
            if !permissions.installs {
                return Err(usage("--install-url needs --allow-installs"));
            }
            choosing::apk_filters(parsed.value("platform"), parsed.value("kind")).map_err(usage)?;
            crate::download::check(address, install_sha256)
                .map_err(|problem| usage(problem.to_string()))?;
        }
        None if install_sha256.is_some() => {
            return Err(usage("--sha256 goes with --install-url"));
        }
        None => {}
    }
    let physical = parsed.has("physical");
    if physical {
        for option in PHYSICAL_REFUSES {
            if parsed.value(option).is_some() || parsed.has(option) {
                return Err(usage(format!(
                    "--{option} does not apply with --physical: {}",
                    match *option {
                        "booking" => "the booking already names its device",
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
    // A booking made elsewhere has its run already.
    let run = match parsed.value("booking") {
        Some(_) => None,
        None => caller::run(parsed).map_err(usage)?,
    };
    let agent = caller::label(parsed).map_err(usage)?;
    let metadata = crate::flow::meta(parsed).map_err(usage)?;
    let tier = choosing::tier(parsed, "service-keep", "service-except").map_err(usage)?;
    let label = parsed.value("label");
    if label.is_some_and(|label| !tether_hub_link::choice::valid_label(label)) {
        return Err(usage(tether_hub_link::choice::LABEL_RULE));
    }
    let unkept = choosing::keeps_nothing(parsed).map_err(usage)?;
    for option in ["share-live", "watch-private", "allow-recordings"] {
        if unkept && parsed.has(option) {
            return Err(usage(format!(
                "--{option} keeps or shows something of the device, which --retention none rules out"
            )));
        }
    }
    let meta = choosing::booking_meta(parsed).map_err(usage)?;
    let origin = origin(parsed.value("hub")).map_err(usage)?;
    let mut client = HttpClient::hub(&origin, "--hub", Some(token)).map_err(usage)?;
    if physical {
        client = client.with_real_devices();
    }
    if !meta.is_empty() && !choosing::offers(&client, choosing::META)? {
        return Err(choosing::too_old("--booking-meta"));
    }
    let mut criteria = None;
    let mut pinned_filters = Map::new();
    let mut pinned_require = None;
    let (target, booking_id, existing) = if let Some(booking) = parsed.value("booking") {
        for option in choosing::NAMES.iter().copied().chain([
            "device",
            "service-tier",
            "retention",
            "label",
            "wait",
            "lease-seconds",
            "max-lease-seconds",
            "run",
            "no-run",
            "agent-label",
            "meta",
            "booking-meta",
            "keep",
        ]) {
            if parsed.value(option).is_some() || parsed.has(option) {
                return Err(usage(format!(
                    "--{option} does not apply with --booking; the booking already fixed it"
                )));
            }
        }
        if tether_hub_link::dial::booking_timestamp(booking).is_none() {
            return Err(usage("Use a booking ID from bookings new-id."));
        }
        // The booking names its device, and the holder reads it there. With the device named here,
        // its listing adds the Mac's idle limit and the names to show.
        let target = match (parsed.value("session"), parsed.value("revision")) {
            (Some(session), Some(revision)) => {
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
                if install_url.is_some()
                    && (target.get("platform").is_some() || target.get("kind").is_some())
                    && !choosing::apk_target(&target)
                {
                    return Err(Problem::new(
                        Code::WrongTarget,
                        "The named device is not an Android emulator. Nothing was downloaded.",
                    ));
                }
                target["revision"] = json!(revision);
                target
            }
            _ => json!({}),
        };
        (target, Some(booking.to_owned()), true)
    } else {
        match book(&client, parsed, tier.is_some() || label.is_some() || unkept)? {
            // The hub chooses.
            Some((wanted, ceiling)) => {
                criteria = Some(json!(wanted));
                (
                    json!({"maxLeaseSeconds":ceiling}),
                    Some(crate::library::booking_id()),
                    false,
                )
            }
            None => {
                if physical {
                    refuse_unbooked(parsed)?;
                }
                let fields = ["pool", "capabilities", "model"]
                    .into_iter()
                    .filter_map(|name| Some((name.to_owned(), json!(parsed.value(name)?))))
                    .collect();
                let filter =
                    tether_hub_link::device_filter::DeviceFilter::parse(&fields).map_err(usage)?;
                pinned_filters = if physical {
                    filter.pinned_fields()
                } else {
                    filter.named_booking_fields()
                };
                if physical && pinned_filters.contains_key("model") {
                    return Err(usage(
                        "A direct --physical claim cannot recheck a measured --model key. This check requires a booking.",
                    ));
                }
                if physical && !pinned_filters.is_empty() {
                    return Err(usage(
                        "A direct --physical claim cannot recheck the requested --capabilities. This check requires a booking.",
                    ));
                }
                // Tags and pool declarations can change without a new revision. Use the same
                // checked combination of --tag and --require as a booking by match.
                pinned_require = choosing::criteria(parsed, physical).map_err(usage)?.require;
                let target = select(&client, parsed, asked_wait)?;
                (target, (!physical).then(crate::library::booking_id), false)
            }
        }
    };
    // Only a booking has a run: a lab phone held without one has nothing to close.
    let run_id = caller::run_to_book(&client, run.filter(|_| booking_id.is_some()))?;
    let wait = match &criteria {
        Some(_) => asked_wait,
        None => Some(queue_wait(asked_wait, &target)),
    };
    let ceiling = target["maxLeaseSeconds"].as_u64().unwrap_or(USUAL_CEILING);
    let (lease, max) = lengths(lease, max, keep, booking_id.is_none(), ceiling)?;
    let text = |key: &str| target[key].as_str().map(clean);
    let config = Config {
        name: name.clone(),
        origin,
        session_id: target["sessionId"].as_str().unwrap_or_default().to_owned(),
        revision: target["revision"].as_str().unwrap_or_default().to_owned(),
        booking_id: booking_id.clone(),
        criteria,
        pinned_filters,
        pinned_require,
        service_tier: tier.as_ref().map(choosing::asked_tier),
        label: label.map(str::to_owned),
        keeps_nothing: unkept,
        meta,
        physical,
        existing_booking: existing,
        run_id,
        agent_label: agent,
        metadata,
        lease_seconds: lease,
        usual_lease_seconds: LEASE_SECONDS.min(ceiling).min(max.unwrap_or(LEASE_SECONDS)),
        max_lease_seconds: max,
        wait_seconds: wait,
        boot: parsed.has("boot"),
        keep,
        idle_seconds: idle,
        idle_limit_seconds: target["idleTimeoutSeconds"].as_u64(),
        start_seconds: target["startSeconds"].as_u64(),
        bind_pid,
        permissions,
        typing: match parsed.value("typing") {
            None | Some("auto") => None,
            Some(route @ ("direct" | "keys")) => Some(route.to_owned()),
            Some(_) => return Err(usage("Use --typing auto, direct or keys.")),
        },
        device: text("displayName").or_else(|| text("name")),
        platform: text("platform").map(|platform| match target["osVersion"].as_str() {
            Some(os) => format!("{platform} {}", clean(os)),
            None => platform,
        }),
        host: text("host"),
        host_system: text("hostSystem"),
        install_url: install_url.map(str::to_owned),
        install_sha256: install_sha256.map(str::to_owned),
        borrow: None,
    };
    if !(config.session_id.is_empty() && booking_id.is_some())
        && !crate::fleet_mcp::devices::valid_session(&config.session_id)
    {
        return Err(usage("Check the session ID and revision."));
    }
    let ready = start_holder(&config, token, &mut |_| ()).map_err(|problem| {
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
    let session = record.session_id.as_deref().unwrap_or(&config.session_id);
    match &booking_id {
        Some(booking) => println!("  session {session}  booking {booking}"),
        None => println!("  session {session}  lab phone"),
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
    if let Some(url) = &record.watch_url {
        println!("  watch {url}");
    }
    println!("Run tether-fleet device disconnect {name} when you are done.");
    Ok(exit::OK)
}

/// Whether the hub makes one booking for a device it chooses itself, and then what the device must
/// be and the longest booking the hub allows. None is a device this program chooses: the caller
/// named one, or the hub is from before that. `extra` says that the booking needs such a hub.
fn book(
    client: &HttpClient,
    parsed: &Parsed,
    extra: bool,
) -> Result<Option<(Match, u64)>, Problem> {
    if parsed.value("revision").is_some() && parsed.value("session").is_none() {
        return Err(usage("--revision needs --session"));
    }
    let named = ["session", "device"]
        .into_iter()
        .find(|option| parsed.value(option).is_some());
    let new = choosing::NEW_NAMES
        .iter()
        .find(|option| choosing::given(parsed, option));
    let physical = parsed.has("physical");
    if let Some(named) = named {
        if let Some(new) = new {
            return Err(usage(format!(
                "--{new} cannot be combined with --{named}. It applies only when the hub chooses a device."
            )));
        }
        if physical && extra {
            return Err(usage(format!(
                "--label with --physical requires a booking. A phone named by --{named} is held without one."
            )));
        }
        if !extra {
            return Ok(None);
        }
    }
    let mut wanted = choosing::criteria(parsed, physical).map_err(usage)?;
    if named.is_none() {
        if parsed.value("install-url").is_some() {
            choosing::apk_match(&mut wanted).map_err(usage)?;
        }
        wanted = choosing::with_default_baseline(wanted).map_err(usage)?;
    }
    let new = new
        .copied()
        .or(wanted.baseline.is_some().then_some(choosing::BASELINE.long));
    let status = match crate::library::token_status(client) {
        Ok(status) if choosing::names(&status, choosing::BY_MATCH) => status,
        Err(problem) if !problem.is(Code::HubTooOld) => return Err(problem),
        _ => {
            return match new {
                Some(new) => Err(choosing::too_old(&format!("--{new}"))),
                None if extra => Err(choosing::too_old(
                    "--service-tier, --retention and --label of a booking",
                )),
                None => Ok(None),
            };
        }
    };
    if choosing::keeps_nothing(parsed).map_err(usage)?
        && !choosing::names(&status, choosing::KEEPS_NOTHING)
    {
        return Err(choosing::too_old("--retention"));
    }
    if let Some((option, _)) = choosing::unknown_to(&status, &json!(wanted)) {
        return Err(choosing::too_old(&format!("--{option}")));
    }
    if named.is_some() {
        return Ok(None);
    }
    let ceiling = choosing::ceiling(&status).unwrap_or(USUAL_CEILING);
    Ok(Some((wanted, ceiling)))
}

/// What only a booking has. A lab phone the caller named, or one of a hub that books virtual
/// devices only, is claimed without one.
fn refuse_unbooked(parsed: &Parsed) -> Result<(), Problem> {
    if parsed.value("pool").is_some() {
        return Err(usage(
            "A direct --physical claim cannot recheck --pool. A phone named by --session or --device is held directly. This check requires a booking.",
        ));
    }
    if parsed.value("require").is_some() || parsed.value("tag").is_some() {
        return Err(usage(
            "A direct --physical claim cannot recheck --tag or --require. If any matching phone is acceptable, use a hub that books lab phones and leave out --session and --device.",
        ));
    }
    for option in ["run", "keep", "max-lease-seconds"] {
        if parsed.value(option).is_some() || parsed.has(option) {
            return Err(usage(format!(
                "--{option} does not apply with --physical here: a phone you name, or any phone of an older hub, is held without a booking"
            )));
        }
    }
    Ok(())
}

/// What a lab phone's hold cannot have (docs/fleet-lab-phones.md): the actions the Mac refuses on
/// a real phone.
const PHYSICAL_REFUSES: &[&str] = &[
    "booking",
    "kind",
    "image",
    "image-tag",
    "baseline",
    "create",
    "allow-download",
    "service-tier",
    "retention",
    "boot",
    "install-url",
    "allow-files",
    "allow-ports",
    "allow-adb",
    "share-verified-flows",
    "allow-hosts",
    "allow-egress",
    "allow-device-changes",
    "allow-logs",
    "allow-guest-commands",
    "allow-save-baseline",
];

/// The length and the total to ask for. `ceiling` is the longest hold the device's listing names.
/// A length nobody gave stays with the hub, except for a device held without a booking, a lab
/// phone: the hub does not count its time, so this program does.
fn lengths(
    lease: Option<u64>,
    max: Option<u64>,
    keep: bool,
    unbooked: bool,
    ceiling: u64,
) -> Result<(Option<u64>, Option<u64>), Problem> {
    if unbooked {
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

pub(super) fn permissions(parsed: &Parsed) -> Result<Permissions, Problem> {
    let permissions = Permissions {
        files: spec::FleetDeviceAccess::folder(parsed).map_err(usage)?,
        ports: parsed.has("allow-ports"),
        adb: parsed.has("allow-adb"),
        hosts: spec::FleetDeviceAccess::hosts(parsed).map_err(usage)?,
        egress: spec::FleetDeviceAccess::egress(parsed).map_err(usage)?,
        device_changes: parsed.has("allow-device-changes"),
        logs: parsed.has("allow-logs"),
        guest_commands: parsed.has("allow-guest-commands"),
        save_baseline: parsed.has("allow-save-baseline"),
        screenshots: parsed.has("allow-screenshots"),
        installs: parsed.has("allow-installs"),
        private_downloads: parsed.has("allow-private-downloads"),
        clear_state: parsed.has("allow-clear-state"),
        recordings: parsed.has("allow-recordings"),
        share_live: parsed.has("share-live"),
        watch_private: spec::FleetDeviceAccess::watch_private(parsed).map_err(usage)?,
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
        ("pool", "pool"),
    ] {
        if let Some(value) = parsed.value(option) {
            filters.insert(key.into(), json!(value));
        }
    }
    // Match the spacing accepted when --tag becomes the booking's requirements.
    if let Some(tags) = parsed.value("tag") {
        filters.insert(
            "tag".into(),
            json!(tether_hub_link::mac::entries(tags).join(",")),
        );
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
    let apk = parsed.value("install-url").is_some();
    if apk {
        filters.insert("platform".into(), json!("android"));
        filters.insert("kind".into(), json!("emulator"));
    }
    let page = crate::library::list(client, "devices", &filters).map_err(reach)?;
    let listed = page["items"].as_array().map_or(&[][..], Vec::as_slice);
    if physical && !listed.iter().all(lab_phone) {
        return Err(crate::library::no_lab_phones());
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
                && (!apk || choosing::apk_target(row))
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
            "The device's discovery revision changed. List devices and confirm the same device before using its new --revision.",
        ));
    }
    if parsed.value("device").is_some() && candidates.len() > 1 {
        return Err(usage(
            "Several fleet devices have that name. Use --session.",
        ));
    }
    // Discovery accepts a model label that spells a key. As at grant, a
    // booking for a key needs the measurement, even when the session is pinned.
    if filters.contains_key("model") {
        let asked =
            tether_hub_link::device_filter::DeviceFilter::for_booking(&filters).map_err(usage)?;
        candidates.retain(|row| asked.matches(row));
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
            if apk {
                "No matching Android emulator for --install-url. Check the requested device."
            } else if physical {
                "No matching lab phone. See why with tether-fleet devices explain --physical."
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
/// `told` hears what the holder of a `borrow` says before that.
pub(super) fn start_holder(
    config: &Config,
    token: &str,
    told: &mut dyn FnMut(&Value),
) -> Result<Value, Problem> {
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
    let mut said = child.stdout.take().map(BufReader::new);
    let answer = loop {
        let mut line = String::new();
        let read = (said.as_mut()).map(|said| said.take(64 * 1024).read_line(&mut line));
        match read {
            Some(Ok(length)) if length > 0 => match serde_json::from_str::<Value>(&line) {
                Ok(step) if step["progress"].is_object() => told(&step["progress"]),
                answer => break answer.ok(),
            },
            _ => break None,
        }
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

    #[test]
    fn save_result_needs_a_matching_version_and_digest_in_both_output_modes() {
        use super::super::wire::{MAX_ANSWER, MAX_CALL, read_frame, write_frame};
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};

        // A holder started before a rebuild can still answer the same command version.
        let run = |answer: Answer, json: bool| {
            let root = tempfile::tempdir_in("/tmp").unwrap();
            let store = Store::at(root.path().join("devices")).unwrap();
            let lock = store.lock("prep").unwrap();
            store
                .write(&Record {
                    name: "prep".into(),
                    state: "held".into(),
                    ..Record::default()
                })
                .unwrap();
            let path = store.socket("prep").unwrap();
            let socket = UnixListener::bind(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let holder = std::thread::spawn(move || {
                let (mut stream, _) = socket.accept().unwrap();
                drop(socket);
                let request: Call = read_frame(&mut stream, MAX_CALL).unwrap();
                assert_eq!(request.tool, SAVE_BASELINE);
                assert_eq!(request.arguments["name"], "shop@1");
                write_frame(&mut stream, &answer, MAX_ANSWER).unwrap();
                drop(lock);
            });
            let mut args = vec!["--yes", "--name", "prep"];
            if json {
                args.push("--json");
            }
            let code = action(&parse(&args), "save-baseline", &["shop@1"], &store).unwrap();
            holder.join().unwrap();
            code
        };
        let saved = |name: &str, digest: Value| {
            Answer::done(json!({"baseline": name, "digest": digest}).to_string())
        };
        for json in [false, true] {
            let valid = json!("ab".repeat(32));
            assert_eq!(run(saved("shop@1", valid.clone()), json), exit::OK);
            let mut uncertain = saved("shop@1", valid.clone());
            uncertain.outcome = "unknown".into();
            for answer in [
                saved("shop@1", Value::Null),
                saved("shop@1", json!("g".repeat(64))),
                saved("shop@2", valid),
                Answer::done("no result"),
                uncertain,
            ] {
                assert_eq!(run(answer, json), exit::HOLD_ENDED);
            }
        }
    }

    #[test]
    fn losing_the_holder_during_a_save_does_not_suggest_repeating_it() {
        let answer = lost("prep", SAVE_BASELINE, &Map::new());
        assert_eq!(answer.outcome, "unknown");
        assert_eq!(answer.code, 8);
        let problem = answer.problem.unwrap();
        assert_eq!(problem["code"], "outcome_unknown");
        assert_eq!(problem["retryable"], false);
        let said = answer.text.unwrap();
        assert!(said.contains("tether-fleet bookings status ID"));
        assert!(said.contains("Do not repeat the save"));
        assert_eq!(problem["message"], said);
        let other = lost("prep", "read_tree", &Map::new());
        assert!(!other.text.unwrap().contains("bookings status"));
    }

    fn parse(words: &[&str]) -> Parsed {
        let args = words
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>();
        spec::parse(&args, &OPTIONS.iter().collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_name_is_free_once_its_ended_holder_exits_but_never_while_one_is_held() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::at(root.path().join("devices")).unwrap();
        let write = |state: &str| {
            let record = Record {
                name: "phone".into(),
                state: state.into(),
                ..Record::default()
            };
            store.write(&record).unwrap();
        };
        let lock = store.lock("phone").unwrap();
        write("held");
        assert!(name_taken(&store, "phone", Duration::from_secs(60)));
        write("ended");
        assert!(name_taken(&store, "phone", Duration::ZERO));
        let exit = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(lock);
        });
        assert!(!name_taken(&store, "phone", Duration::from_secs(60)));
        exit.join().unwrap();
    }

    #[test]
    fn a_value_stays_text_in_every_shell() {
        let value = "it's \\ $(no) `no` \u{2019}; x";
        let variables = [("TETHER_PLATFORM", value.to_owned())];
        assert_eq!(
            Shell::Sh.write(&variables),
            "export TETHER_PLATFORM='it'\\''s \\ $(no) `no` \u{2019}; x'\n"
        );
        assert_eq!(
            Shell::Fish.write(&variables),
            "set -gx TETHER_PLATFORM 'it\\'s \\\\ $(no) `no` \u{2019}; x'\n"
        );
        assert_eq!(
            Shell::Powershell.write(&variables),
            "$env:TETHER_PLATFORM = 'it''s \\ $(no) `no` \u{2019}\u{2019}; x'\n"
        );
        let script = format!(
            "{}printf %s \"$TETHER_PLATFORM\"",
            Shell::Sh.write(&variables)
        );
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(output.stdout, value.as_bytes());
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
        assert!(
            permissions(&parse(&["--watch-private"]))
                .unwrap()
                .watch_private
        );
        for conflict in [
            "--share-live",
            "--live-grid",
            "--share-verified-flows",
            "--physical",
        ] {
            assert!(permissions(&parse(&["--watch-private", conflict])).is_err());
        }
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
        assert_eq!(
            read("reverse", "8081:API.internal:443", false),
            Some(json!({"action":"reverse","devicePort":8081,"host":"api.internal:443"}))
        );
        assert_eq!(
            read("reverse", "8081:[2001:db8::1]:443", false),
            Some(json!({"action":"reverse","devicePort":8081,"host":"[2001:db8::1]:443"}))
        );
        for (direction, ports, close) in [
            ("reverse", "8081:0", false),
            ("reverse", "8081:api.internal", false),
            ("reverse", "8081:https://api.internal:443", false),
            ("reverse", "8081:api.internal:443", true),
            ("forward", "8081:api.internal:443", false),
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
        let fetch =
            |words: &[&str], from| files_arguments(words, false, from).ok().map(Value::Object);
        let read = |words: &[&str], force| {
            files_arguments(words, force, (None, None))
                .ok()
                .map(Value::Object)
        };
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
        // An address names the entry where the person did not, and takes no local path.
        let address = "https://example.com/builds/app.apk?token=a/b";
        let digest = "a".repeat(64);
        assert_eq!(
            fetch(&["put"], (Some(address), None)),
            Some(json!({"action":"put","url":address,"name":"app.apk"}))
        );
        assert_eq!(
            fetch(&["put", "seed"], (Some(address), Some(&digest))),
            Some(json!({"action":"put","url":address,"name":"seed","sha256":digest}))
        );
        for (words, from) in [
            (&["put"][..], (Some("https://example.com/"), None)),
            (&["put", "a", "b"][..], (Some(address), None)),
            (&["get", "a"][..], (Some(address), None)),
            (&["put", "seed.json"][..], (None, Some(digest.as_str()))),
        ] {
            assert!(fetch(words, from).is_none(), "{words:?}");
        }
    }

    #[test]
    fn port_rules_and_entries_are_shown_as_sentences_and_adb_as_shell_lines() {
        let rule = json!({"direction":"reverse","devicePort":8081,"localPort":3000,"open":false,"note":"Why."});
        assert_eq!(
            channel_text(&json!({"rules":[rule]}).to_string()),
            "ended localhost:8081 on the device leads to localhost:3000 on this computer: Why."
        );
        let rule = json!({"direction":"reverse","devicePort":8081,"target":"api.internal:443","open":true});
        assert_eq!(
            channel_text(&json!({"rule":rule}).to_string()),
            "localhost:8081 on the device leads to api.internal:443 through this computer."
        );
        let rule = json!({"direction":"egress","devicePort":24001,"localPort":0,"open":true});
        assert_eq!(
            channel_text(&json!({"rules":[rule]}).to_string()),
            "open  the emulator's web traffic goes through this computer"
        );
        assert_eq!(channel_text(r#"{"rules":[]}"#), "No port rules.");
        assert_eq!(
            channel_text(r#"{"entries":[{"name":"a","kind":"file","size":3}],"usedBytes":3}"#),
            "a (file, 3 bytes)\n1 entries, 3 bytes in all"
        );
        assert_eq!(channel_text("plain"), "plain");
        let adb = json!({"adb":{"port":50123,"serial":"tether-50123"},"environment":{
            "ADB_SERVER_SOCKET":"tcp:127.0.0.1:50123","ANDROID_SERIAL":"tether-50123"}});
        assert_eq!(
            channel_text(&adb.to_string()),
            "export ADB_SERVER_SOCKET=tcp:127.0.0.1:50123\nexport ANDROID_SERIAL=tether-50123"
        );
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
