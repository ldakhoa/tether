//! `borrow` and `return`: a device of one's own by its name, and back again.
//!
//! `borrow` is `device connect` with other defaults. The hub reads the name and the system, has a
//! Mac make the device when none is free, and keeps a place in line while this waits. The hold it
//! leaves behind is one of `device connect`, so every `device` command acts on it.

use std::time::Duration;

use serde_json::{Map, Value, json};
use tether_hub_link::choice::Match;
use tether_hub_link::device_traits::slug;
use tether_hub_link::names;
use tether_hub_link::refusal::Code;

use super::client::{
    self, EXIT_WAIT, LONGEST_LEASE, NAME_VARIABLE, OPTIONS, Outcome, PRUNE_AFTER, Shell, clean,
    clock, name_taken, summary, time_left, usage, variables,
};
use super::exit;
use super::holder::{Config, USUAL_CEILING, process_start};
use super::line::Borrow;
use super::store::{Record, Store, name_rule, valid_name};
use crate::caller;
use crate::choosing;
use crate::http_client::HttpClient;
use crate::problem::{Problem, wants_json};
use crate::spec::{self, Opt, Parsed};
use crate::token::Given;

/// Without a command for so long the device is given back, unless its Mac allows less.
const IDLE: u64 = 900;
/// The longest `--wait`.
const LONGEST_WAIT: u64 = 86_400;
/// How many names are tried for a hold that got none.
const NAMES: usize = 100;

/// The options that mean the same as with `device connect`.
const SHARED: &[&str] = &[
    "hub",
    "token-file",
    "json",
    "help",
    "platform",
    "pool",
    "tag",
    "retention",
    "run",
    "no-run",
    "agent-label",
    "meta",
    "booking-meta",
    "allow-download",
    "allow-screenshots",
    "allow-installs",
    "allow-clear-state",
    "allow-recordings",
    "watch-private",
    "allow-files",
    "allow-ports",
    "allow-device-changes",
    "allow-logs",
    "allow-guest-commands",
];
const OWN: &[Opt] = &[
    Opt::value(
        "os",
        "version",
        "The system: 27.1, any 27, 26.2+ for that or newer, 26-27, or api35 for Android. Default: the newest installed.",
    ),
    Opt::value(
        "name",
        "name",
        "What to call the device on this computer (default: made from what it is).",
    )
    .short('n'),
    Opt::value(
        "wait",
        "time",
        "Leave the line after this time, such as 90s, 10m or 2h (default: wait until it is your turn).",
    ),
    Opt::flag("no-wait", "Take what is there or can be made now, or fail."),
    Opt::value(
        "keep-for",
        "time",
        "Give the device back after this time at the latest, up to 12h as the hub allows (default: the hub's own limit).",
    ),
    Opt::value("label", "text", choosing::LABEL_HELP),
    Opt::value(
        "shell",
        "sh|fish|powershell|json",
        "Print only the lines that set the device's variables, for eval.",
    ),
];
const RETURN_ALL: Opt = Opt::flag("all", "Give every device back that this computer holds.");

const HELP: &str = "borrow — get a device of your own by its name, for as long as you use it

  borrow [DEVICE] [--os VERSION] [--platform ios|android] [--name NAME]
         [--wait TIME | --no-wait] [--keep-for TIME] [--allow-download]
         [--json | --shell sh] [permissions]
                           Hold a device in the background, and say what it is called
  borrow [DEVICE] … -- COMMAND [ARGUMENT…]
                           Hold it while the command runs. The exit status is the command's own

DEVICE is a name such as \"iPhone 17 Pro\", \"Pixel 9\" or iPad. Without one it is any phone of
--platform. A free device comes at once. When none is free a Mac makes one, and while every Mac
is full you wait in line; Control-C leaves it. The device is deleted once it is given back if it
was made for you.

Nothing is installed for you unless you say --allow-download with one exact --os: a Mac whose owner
allows it then installs that system first, when no Mac has it.

The device goes back with return NAME, 15 minutes after its last command (sooner where its Mac
allows less), or when --keep-for is over.
Exit status 10: there is no such device or system here. 11: no device was free in time.
12: the hold ended while the command ran.

Example:
  tether borrow \"iPhone 17 Pro\" --os 27.1
  tether borrow \"Pixel 9\" -- npm run e2e";

const RETURN_HELP: &str = "return — give a borrowed device back

  return [NAME]            The device by that name (default: TETHER_FLEET_DEVICE, or the only one)
  return --all             Every device this computer holds

A device that was made for you is deleted. Its data is gone with it.

Example:
  tether return iphone-17-pro";

fn options() -> Vec<&'static Opt> {
    OPTIONS
        .iter()
        .filter(|option| SHARED.contains(&option.long))
        .chain(OWN)
        .collect()
}

/// A time as a person writes it: `90`, `90s`, `10m`, `2h`.
fn seconds(text: &str) -> Option<u64> {
    let (number, unit) = match text.as_bytes().last()? {
        b's' => (&text[..text.len() - 1], 1),
        b'm' => (&text[..text.len() - 1], 60),
        b'h' => (&text[..text.len() - 1], 3600),
        _ => (text, 1),
    };
    let plain = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    plain.then(|| number.parse::<u64>().ok()?.checked_mul(unit))?
}

fn time(parsed: &Parsed, option: &str, most: u64) -> Result<Option<u64>, Problem> {
    let Some(text) = parsed.value(option) else {
        return Ok(None);
    };
    seconds(text)
        .filter(|seconds| (1..=most).contains(seconds))
        .map(Some)
        .ok_or_else(|| {
            usage(format!(
                "--{option} is a time such as 90s, 10m or 2h, up to {}h",
                most / 3600
            ))
        })
}

/// A time for a person to read.
fn words(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..120 => (seconds, "second"),
        _ if seconds.is_multiple_of(3600) => (seconds / 3600, "hour"),
        _ => (seconds / 60, "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// `borrow` and `return` read their words the same way. The first positional is the command.
fn read(args: &[String], word: &str, options: &[&Opt], help: &str) -> Result<Parsed, i32> {
    let program = crate::command_name();
    let json = wants_json(args);
    let refuse = |message: String| usage(message).report(program, json);
    let parsed = spec::parse(args, options)
        .map_err(|error| refuse(format!("{error}; try {program} {word} --help")))?;
    if parsed.has("help") {
        let help = help.replace("\n  tether ", &format!("\n  {program} "));
        println!("{program} {help}\n\nOptions:");
        for option in options {
            let value = option.value.map(|value| format!(" <{value}>"));
            println!(
                "  --{}{}\n      {}",
                option.long,
                value.unwrap_or_default(),
                option.help
            );
        }
        return Err(exit::OK);
    }
    for option in options {
        if !matches!(option.long, "meta" | "booking-meta") && parsed.values(option.long).len() > 1 {
            return Err(refuse(format!("pass --{} only once", option.long)));
        }
    }
    if parsed.positionals.first().map(String::as_str) != Some(word) {
        return Err(refuse(format!(
            "unexpected arguments; try {program} {word} --help"
        )));
    }
    Ok(parsed)
}

/// Runs `borrow …`. `origin` resolves `--hub`, the environment and the saved origin.
pub fn borrow(
    args: &[String],
    given: &Given,
    origin: &dyn Fn(Option<&str>) -> Result<String, String>,
) -> i32 {
    let parsed = match read(args, "borrow", &options(), HELP) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let command = args.iter().any(|word| word == "--");
    take(&parsed, command, given, origin)
        .unwrap_or_else(|problem| problem.report(crate::command_name(), parsed.has("json")))
}

/// Runs `return …`.
pub fn give_back(args: &[String]) -> i32 {
    let mut options = OPTIONS
        .iter()
        .filter(|option| matches!(option.long, "hub" | "json" | "help"))
        .collect::<Vec<_>>();
    options.push(&RETURN_ALL);
    let parsed = match read(args, "return", &options, RETURN_HELP) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    hand_over(&parsed)
        .unwrap_or_else(|problem| problem.report(crate::command_name(), parsed.has("json")))
}

fn hand_over(parsed: &Parsed) -> Outcome {
    let store = Store::open().map_err(usage)?;
    let names = parsed.positionals[1..]
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if names.len() > 1 || !parsed.rest.is_empty() {
        return Err(usage("return takes one NAME, or --all"));
    }
    if names.is_empty() && !parsed.has("all") && variable().is_none() {
        let held = live(&store);
        if held.len() > 1 {
            return Err(usage(format!(
                "Several devices are held here ({}). Say which one, or --all.",
                held.join(", ")
            )));
        }
    }
    client::disconnect(parsed, &names, &store).map_err(|problem| {
        match (problem.code(), names.first()) {
            (Some(Code::NoSession), None) => problem.with_message("No device is held here."),
            (Some(Code::NoSession), Some(name)) => {
                let message = format!("No device is held here as {}.", clean(name));
                problem.with_message(message)
            }
            _ => problem,
        }
    })
}

fn live(store: &Store) -> Vec<String> {
    let mut names = store.names();
    names.retain(|name| store.alive(name));
    names
}

fn variable() -> Option<String> {
    std::env::var(NAME_VARIABLE)
        .ok()
        .filter(|name| !name.is_empty())
}

/// What the words and options ask for.
fn wanted(parsed: &Parsed) -> Result<Match, Problem> {
    let device = parsed.positionals[1..].join(" ");
    let device = Some(device).filter(|name| !name.is_empty());
    if device.is_none() && parsed.value("platform").is_none() {
        return Err(usage(format!(
            "Say which device: {} borrow \"iPhone 17 Pro\", or --platform ios or android for any phone.",
            crate::command_name()
        )));
    }
    let mut wanted = choosing::described(parsed, false);
    wanted.form = device.is_none().then(|| "phone".to_owned());
    wanted.device = device;
    wanted.os = Some(parsed.value("os").unwrap_or(names::NEWEST).to_owned());
    wanted.create = true;
    choosing::check(&wanted).map_err(usage)?;
    Ok(wanted)
}

/// A free name for a hold that got none: the variable's, else what the device is.
fn name_for(store: &Store, wanted: &Match) -> Result<String, Problem> {
    let free = |name: &String| valid_name(name) && !name_taken(store, name, EXIT_WAIT);
    if let Some(name) = variable().filter(free) {
        return Ok(name);
    }
    let what = match (&wanted.device, &wanted.platform) {
        (Some(device), _) => slug(device),
        (None, Some(platform)) => format!("{}-phone", slug(platform)),
        _ => String::new(),
    };
    let short: String = what.chars().take(34).collect();
    let short = Some(short.trim_matches('-').to_owned()).filter(|name| valid_name(name));
    let first = short.unwrap_or_else(|| "device".into());
    (1..=NAMES)
        .map(|number| match number {
            1 => first.clone(),
            _ => format!("{first}-{number}"),
        })
        .find(|name| !store.alive(name))
        .ok_or_else(|| usage("Too many devices are held here. Give some back, or pass --name."))
}

fn take(
    parsed: &Parsed,
    command: bool,
    given: &Given,
    origin: &dyn Fn(Option<&str>) -> Result<String, String>,
) -> Outcome {
    let wanted = wanted(parsed)?;
    if command && parsed.rest.first().is_none_or(String::is_empty) {
        return Err(usage("Give a command after --."));
    }
    let shell = match (parsed.value("shell"), parsed.has("json")) {
        (None, false) => None,
        (Some(_), _) if command => {
            return Err(usage(
                "--shell is for a device that stays; the command has the variables",
            ));
        }
        (None | Some("json"), true) => None,
        (Some(_), true) => return Err(usage("Use --json or --shell, not both")),
        (Some(word), false) => Some(
            Shell::from_word(word)
                .ok_or_else(|| usage("--shell is sh, fish, powershell or json"))?,
        ),
    };
    let wait = match (time(parsed, "wait", LONGEST_WAIT)?, parsed.has("no-wait")) {
        (Some(_), true) => return Err(usage("Use --wait or --no-wait, not both")),
        (None, true) => Some(0),
        (wait, false) => wait,
    };
    let keep_for = time(parsed, "keep-for", LONGEST_LEASE)?;
    let label = parsed.value("label");
    if label.is_some_and(|label| !tether_hub_link::choice::valid_label(label)) {
        return Err(usage(tether_hub_link::choice::LABEL_RULE));
    }
    let store = Store::open().map_err(usage)?;
    let chosen = parsed.value("name").map(str::to_owned);
    if let Some(name) = &chosen {
        if !valid_name(name) {
            return Err(usage(name_rule()));
        }
        if name_taken(&store, name, EXIT_WAIT) {
            return Err(usage(format!(
                "{name} is held already. Give it back with {} return {name}, or choose another --name.",
                crate::command_name()
            )));
        }
    }
    let origin = origin(parsed.value("hub"));
    let token = given.resolve_for(parsed.value("token-file"), origin.as_deref().ok());
    let Some(token) = token
        .map_err(usage)?
        .filter(|token| !token.trim().is_empty())
    else {
        return Err(usage("Set TETHER_HUB_API_TOKEN to a device control token."));
    };
    let permissions = client::permissions(parsed)?;
    let unkept = choosing::keeps_nothing(parsed).map_err(usage)?;
    if unkept && permissions.watch_private {
        return Err(usage("--retention none rules out --watch-private"));
    }
    if permissions.watch_private && (parsed.value("shell").is_some() || !parsed.rest.is_empty()) {
        return Err(usage(
            "Use --watch-private without --shell or a command so you can open the link before acting.",
        ));
    }
    if unkept && parsed.has("allow-recordings") {
        return Err(usage(
            "--allow-recordings keeps something of the device, which --retention none rules out",
        ));
    }
    let meta = choosing::booking_meta(parsed).map_err(usage)?;
    let metadata = crate::flow::meta(parsed).map_err(usage)?;
    let run = caller::run(parsed).map_err(usage)?;
    let agent = caller::label(parsed).map_err(usage)?;
    let origin = origin.map_err(usage)?;
    let hub = HttpClient::hub(&origin, "--hub", Some(&token)).map_err(usage)?;
    let ceiling = lends(&hub, wanted.allow_download)?;
    let run_id = caller::run_to_book(&hub, run)?;
    let most = keep_for.unwrap_or(ceiling);
    // Renewed at half its time, so a hold that is used always has the idle time left.
    let lease = most.min(2 * IDLE);
    let mut config = Config {
        name: String::new(),
        origin,
        session_id: String::new(),
        revision: String::new(),
        booking_id: Some(crate::library::booking_id()),
        criteria: Some(json!(wanted)),
        pinned_filters: Map::new(),
        pinned_require: None,
        service_tier: None,
        label: label.map(str::to_owned),
        keeps_nothing: unkept,
        meta,
        physical: false,
        existing_booking: false,
        run_id,
        agent_label: agent,
        metadata,
        lease_seconds: Some(lease),
        usual_lease_seconds: lease,
        max_lease_seconds: Some(most),
        wait_seconds: None,
        boot: true,
        keep: lease < most,
        idle_seconds: Some(IDLE),
        idle_limit_seconds: None,
        start_seconds: None,
        bind_pid: None,
        permissions,
        typing: None,
        device: None,
        platform: None,
        host: None,
        host_system: None,
        install_url: None,
        install_sha256: None,
        borrow: Some(Borrow {
            wait_seconds: wait,
            command,
        }),
    };
    if command {
        let me = std::process::id();
        let started = process_start(me).ok_or_else(|| usage("Cannot follow this command."))?;
        config.bind_pid = Some((me, started));
    }
    store.prune(PRUNE_AFTER);
    let json = parsed.has("json");
    let mut told = |step: &Value| {
        if json {
            eprintln!("{}", json!({ "progress": step }));
        } else if let Some(sentence) = sentence(step) {
            eprintln!("{sentence}");
        }
    };
    let ready = loop {
        config.name = match &chosen {
            Some(name) => name.clone(),
            None => name_for(&store, &wanted)?,
        };
        store.socket(&config.name).map_err(usage)?;
        match client::start_holder(&config, &token, &mut told) {
            Ok(ready) => break ready,
            // Another `borrow` took the name since it was chosen. That comes before the booking,
            // so nothing was asked for yet.
            Err(problem)
                if chosen.is_none() && problem.is(Code::Usage) && store.alive(&config.name) => {}
            Err(problem) => return Err(problem),
        }
    };
    let record: Record = serde_json::from_value(ready).unwrap_or_default();
    if record.metadata_ignored {
        eprintln!("{}", tether_hub_link::metadata::IGNORED_NOTE);
    }
    let several = live(&store).len() > 1;
    let text = match json {
        true => object(&record).to_string(),
        false => held(&record, several),
    };
    if command {
        eprintln!("{text}");
        return run_with(&parsed.rest, &record, &store);
    }
    match shell {
        Some(shell) => {
            eprintln!("{text}");
            print!("{}", shell.write(&variables(&record)));
        }
        None => println!("{text}"),
    }
    Ok(exit::OK)
}

/// Whether the hub lends by a name, with a `download` if that is asked, and then the longest hold it
/// allows this token.
fn lends(hub: &HttpClient, download: bool) -> Result<u64, Problem> {
    let too_old = || {
        Problem::new(
            Code::HubTooOld,
            "This hub cannot lend a device by its name yet. Update the hub, or use tether-fleet device connect.",
        )
    };
    let status = crate::library::token_status(hub).map_err(|problem| match problem.code() {
        Some(Code::HubTooOld) => too_old(),
        _ => problem,
    })?;
    if !choosing::names(&status, choosing::BORROWS) {
        return Err(too_old());
    }
    if download && !choosing::names(&status, choosing::DOWNLOADS) {
        return Err(choosing::too_old("--allow-download"));
    }
    Ok(choosing::ceiling(&status).unwrap_or(USUAL_CEILING))
}

/// Runs the command with the held device, gives the device back, and answers with the command's
/// exit status.
fn run_with(command: &[String], record: &Record, store: &Store) -> Outcome {
    let name = &record.name;
    let now = || (store.current(name)).filter(|now| now.booking_id == record.booking_id);
    let held = || now().is_some_and(|now| now.state == "held");
    let result = crate::flow::while_held(command, &variables(record), held);
    let result = result.map_err(|problem| {
        let reason = (now().and_then(|now| now.reason)).filter(|_| problem.is(Code::HoldEnded));
        match reason {
            Some(reason) => {
                let message = format!(
                    "The hold ended while the command was running. {}",
                    clean(&reason)
                );
                problem.with_message(message)
            }
            None => problem,
        }
    });
    if held() {
        // The holder answers once the Mac has the device back, and else follows this process.
        let _ = client::call(store, name, "disconnect", Map::new());
        client::wait_until_free(store, name, Duration::from_secs(30));
    }
    result
}

/// `iPhone 17 Pro, iOS 27.1`, from what the hub said about a device.
fn device(step: &Value) -> String {
    let text = |key: &str| step["device"][key].as_str().map(clean);
    let what = text("model").or_else(|| text("name"));
    let what = what.unwrap_or_else(|| "the device".into());
    match (text("platform"), text("osVersion")) {
        (Some(platform), Some(version)) => format!("{what}, {platform} {version}"),
        _ => what,
    }
}

/// `iOS 27.1` or `Android API 35`, from what the hub said a Mac installs.
fn system(step: &Value) -> String {
    let version = step["system"]["version"].as_str().map(clean);
    match (step["system"]["platform"].as_str(), version) {
        (Some("ios"), Some(version)) => format!("iOS {version}"),
        (Some("android"), Some(version)) => format!("Android API {version}"),
        _ => "the system".into(),
    }
}

/// What a person reads about one step of the wait.
pub(crate) fn sentence(step: &Value) -> Option<String> {
    Some(match step["stage"].as_str()? {
        "waiting" => {
            let why = step["code"].as_str().and_then(Code::parse);
            let why = why.map(|code| format!(" {}", code.meaning()));
            match step["place"].as_u64() {
                Some(place) => format!("In line, place {place}.{}", why.unwrap_or_default()),
                None => format!("Waiting for a device.{}", why.unwrap_or_default()),
            }
        }
        "installing" => format!(
            "A Mac installs {}, which no Mac here has yet. That can take many minutes, and goes on if you stop waiting.",
            system(step)
        ),
        "making" => format!("Making {}.", device(step)),
        "starting" => format!("Starting {}.", device(step)),
        "connecting" => format!("Got {}. Checking that it has started.", device(step)),
        "again" if step["keptPlace"] == true => {
            "The hub restarted. Booking again, with the place in line it had.".into()
        }
        "again" => {
            "The hub had heard nothing from here for a minute, and the place in line is gone. Standing in line again.".into()
        }
        "unreachable" => "The hub does not answer. Asking again.".into(),
        _ => return None,
    })
}

/// When the hold ends whatever happens, in Unix seconds.
fn latest(record: &Record) -> Option<i64> {
    Some(record.connected_at? + i64::try_from(record.max_lease_seconds?).ok()?)
}

fn return_command(record: &Record) -> String {
    format!("{} return {}", crate::command_name(), record.name)
}

/// The result with `--json`: what `device status --json` says, when it ends at the latest and how
/// to end it.
fn object(record: &Record) -> Value {
    let mut value = summary(record);
    value["endsAtLatest"] = json!(latest(record));
    value["returnCommand"] = json!(return_command(record));
    value
}

/// The result for a person.
fn held(record: &Record, several: bool) -> String {
    let what = record.device.as_deref().unwrap_or("a device");
    let platform = record.platform.as_deref().map(|it| format!(" ({it})"));
    let host = record.host.as_deref().map(|it| format!(" on {it}"));
    let mut lines = vec![format!(
        "Holding {what}{}{} as {}.",
        platform.unwrap_or_default(),
        host.unwrap_or_default(),
        record.name
    )];
    let end = latest(record).map(clock);
    lines.push(match (record.bound_pid, record.idle_seconds, end) {
        (Some(_), _, Some(end)) => {
            format!("  yours while the command runs, until {end} at the latest")
        }
        (None, Some(idle), Some(end)) => format!(
            "  goes back {} after its last command, or at {end}",
            words(idle)
        ),
        _ => format!("  {} seconds left", time_left(record).unwrap_or_default()),
    });
    if !record.permissions.is_empty() {
        lines.push(format!("  allowed {}", record.permissions.join(", ")));
    }
    if let Some(url) = &record.watch_url {
        lines.push(format!("  watch {url}"));
    }
    if record.bound_pid.is_none() {
        let name = match several {
            true => format!(" --name {}", record.name),
            false => String::new(),
        };
        lines.push(format!(
            "Use it with tether-fleet device, such as tether-fleet device elements{name}."
        ));
        lines.push(format!("Give it back with {}.", return_command(record)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Parsed {
        let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        spec::parse(&args, &options()).unwrap()
    }

    #[test]
    fn every_shared_option_is_one_of_device_connect_and_no_name_is_there_twice() {
        let options = options();
        assert_eq!(options.len(), SHARED.len() + OWN.len());
        let mut names = options.iter().map(|it| it.long).collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), options.len());
    }

    #[test]
    fn a_time_is_a_number_with_or_without_a_unit() {
        for (text, wanted) in [
            ("90", Some(90)),
            ("90s", Some(90)),
            ("10m", Some(600)),
            ("2h", Some(7200)),
            ("", None),
            ("m", None),
            ("1.5h", None),
            ("-5", None),
            ("+5", None),
            ("10 m", None),
            ("99999999999999999999h", None),
            ("9999999999999999999h", None),
        ] {
            assert_eq!(seconds(text), wanted, "{text}");
        }
        assert!(
            time(
                &parse(&["borrow", "--keep-for", "13h"]),
                "keep-for",
                LONGEST_LEASE
            )
            .is_err()
        );
        assert!(time(&parse(&["borrow", "--wait", "0"]), "wait", LONGEST_WAIT).is_err());
        assert_eq!(
            [45, 300, 3600, 7200, 5400].map(words),
            ["45 seconds", "5 minutes", "1 hour", "2 hours", "90 minutes"]
        );
    }

    #[test]
    fn the_words_say_what_the_device_must_be() {
        let asked = |words: &[&str]| wanted(&parse(words)).map(|it| json!(it));
        assert_eq!(
            asked(&["borrow", "iPhone 17 Pro", "--os", "27.1"]).unwrap(),
            json!({"device": "iPhone 17 Pro", "os": "27.1", "create": true})
        );
        // The quotes may be forgotten, and the newest system is meant without --os.
        assert_eq!(
            asked(&["borrow", "Pixel", "9", "--pool", "ci"]).unwrap(),
            json!({"device": "Pixel 9", "os": "newest", "create": true, "pool": "ci"})
        );
        assert_eq!(
            asked(&["borrow", "--platform", "android"]).unwrap(),
            json!({"platform": "android", "form": "phone", "os": "newest", "create": true})
        );
        assert_eq!(
            asked(&["borrow", "Pixel 9", "--os", "api35", "--allow-download"]).unwrap(),
            json!({"device": "Pixel 9", "os": "api35", "create": true, "allowDownload": true})
        );
        for wrong in [
            &["borrow"][..],
            &["borrow", "iPhone 17", "--allow-download"],
            &["borrow", "iPhone 17", "--allow-download", "--os", "26+"],
            &["borrow", "iPhone 17", "--os", "new"],
            &["borrow", "--platform", "windows"],
        ] {
            assert!(asked(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_step_is_one_sentence_without_what_a_hub_could_smuggle_in() {
        let device = json!({"model": "iPhone\u{1b}[2J 17", "platform": "iOS", "osVersion": "27.1"});
        assert_eq!(
            sentence(&json!({"stage": "making", "device": device})).unwrap(),
            "Making iPhone[2J 17, iOS 27.1."
        );
        assert_eq!(
            sentence(&json!({"stage": "waiting", "place": 2, "code": "running_limit"})).unwrap(),
            format!("In line, place 2. {}", Code::RunningLimit.meaning())
        );
        assert_eq!(
            sentence(&json!({"stage": "waiting", "place": null, "code": "<b>"})).unwrap(),
            "Waiting for a device."
        );
        let told = |platform: &str, version: &str| {
            let system = json!({"platform": platform, "version": version});
            sentence(&json!({"stage": "installing", "system": system})).unwrap()
        };
        assert!(told("ios", "27.1\u{1b}[2J").starts_with("A Mac installs iOS 27.1[2J, "));
        assert!(told("android", "35").starts_with("A Mac installs Android API 35, "));
        assert!(told("other", "1").starts_with("A Mac installs the system, "));
        assert!(sentence(&json!({"stage": "a_later_word"})).is_none());
    }

    #[test]
    fn the_result_says_when_the_hold_ends_and_how_to_end_it() {
        let mut record = Record {
            name: "phone".into(),
            state: "held".into(),
            device: Some("Test iPhone".into()),
            platform: Some("iOS 27.1".into()),
            host: Some("Test Mac".into()),
            connected_at: Some(0),
            max_lease_seconds: Some(3600),
            idle_seconds: Some(900),
            ..Record::default()
        };
        let text = held(&record, false);
        assert!(text.starts_with("Holding Test iPhone (iOS 27.1) on Test Mac as phone."));
        assert!(text.contains("15 minutes after its last command, or at 01:00:00 UTC"));
        assert!(text.ends_with("return phone."), "{text}");
        assert!(held(&record, true).contains("--name phone"));
        assert_eq!(object(&record)["endsAtLatest"], 3600);
        record.bound_pid = Some(7);
        assert!(!held(&record, false).contains("return"));
    }
}
