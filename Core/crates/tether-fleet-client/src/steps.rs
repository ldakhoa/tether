//! The words of the commands that act inside a device, read the same way by `tether` for a device
//! of this Mac and by `tether-fleet device` for a held one. Each gives the name of a tool and its
//! arguments; what a device or a hold takes is checked where they go.

use std::path::Path;

use serde_json::{Map, Value, json};
use tether_core::app_actions::{PermissionChange, PrivacyService};

use crate::spec::{Opt, Parsed};

/// A tool and its arguments, or what is wrong with the words.
pub type Built = Result<(&'static str, Map<String, Value>), String>;

/// One of the commands for a held device.
pub struct Step {
    pub name: &'static str,
    pub usage: &'static str,
    pub summary: &'static str,
    pub options: &'static [Opt],
    pub max_positionals: usize,
    pub build: fn(&Parsed) -> Built,
}

const fn command(
    name: &'static str,
    usage: &'static str,
    summary: &'static str,
    options: &'static [Opt],
    max_positionals: usize,
    build: fn(&Parsed) -> Built,
) -> Step {
    Step {
        name,
        usage,
        summary,
        options,
        max_positionals,
        build,
    }
}

/// The commands of `tether-fleet device` that act inside the held device, beside `shell`.
pub const COMMANDS: &[Step] = &[
    command(
        "apps",
        "[--system] [--running]",
        "The apps on the device.",
        APPS_OPTIONS,
        0,
        apps_with_running,
    ),
    command("foreground", "", "The app in front.", &[], 0, foreground),
    command(
        "uninstall",
        "BUNDLE_ID",
        "Remove an app and its data. The person at the Mac is asked every time.",
        &[],
        1,
        uninstall,
    ),
    command(
        "permissions",
        "list BUNDLE_ID | grant|revoke|reset SERVICE BUNDLE_ID",
        "Read or change what an app may use. Goes back when the hold ends.",
        PERMISSION_OPTIONS,
        3,
        permissions,
    ),
    command(
        "defaults",
        "BUNDLE_ID [get [KEY] | set KEY VALUE [--type TYPE] | delete KEY] [--domain NAME]",
        "An app's preferences. They are the app's data and stay. The app reads a change when it starts again.",
        DEFAULTS_OPTIONS,
        4,
        defaults,
    ),
    command(
        "settings",
        "[get | set SETTING VALUE]",
        "The device's settings, such as appearance. They go back when the hold ends.",
        &[],
        3,
        device_settings,
    ),
    command(
        "language",
        "LANGUAGE [--region CODE] | LOCALE",
        "The device's language and region, such as fr --region CA or fr_CA.",
        LANGUAGE_OPTIONS,
        1,
        language,
    ),
    command(
        "timezone",
        "ZONE",
        "The device's time zone, such as Asia/Singapore.",
        &[],
        1,
        timezone,
    ),
    command(
        "location",
        "set LATITUDE,LONGITUDE | route POINT POINT… [--speed M/S] | clear",
        "Where the device believes it is.",
        LOCATION_OPTIONS,
        usize::MAX,
        location,
    ),
    command(
        "status-bar",
        "clean | set [options] | clear",
        "What the status bar shows, for pictures.",
        STATUS_BAR_OPTIONS,
        1,
        status_bar,
    ),
    command(
        "push",
        "BUNDLE_ID PAYLOAD | BUNDLE_ID --title TEXT --body TEXT",
        "Send an app a notification. PAYLOAD is a JSON file, JSON, or - for stdin.",
        PUSH_OPTIONS,
        2,
        push,
    ),
    command(
        "logs",
        "[--process NAME] [--text TEXT] [--last SECONDS]",
        "The newest log lines of the device since the hold began.",
        LOGS_OPTIONS,
        0,
        logs,
    ),
    command(
        "crashes",
        "[--app NAME] [--wait SECONDS]",
        "Crash and hang reports since the hold began.",
        CRASHES_OPTIONS,
        0,
        crashes,
    ),
    command(
        "crash",
        "ID | --latest [--app NAME] [--raw]",
        "Read one report.",
        CRASH_OPTIONS,
        1,
        crash,
    ),
    command(
        "sms",
        "NUMBER TEXT",
        "Let a text message arrive (emulators).",
        &[],
        usize::MAX,
        sms,
    ),
    command(
        "incoming-call",
        "[ring | end] NUMBER",
        "Let a call ring, or end it (emulators).",
        &[],
        2,
        incoming_call,
    ),
    command(
        "keychain",
        "reset",
        "Empty the simulator's keychain. The person at the Mac is asked every time.",
        &[],
        1,
        keychain,
    ),
    command(
        "biometric",
        "face-id|touch-id enroll|unenroll|match|nonmatch",
        "Answer Face ID or Touch ID on a simulator. The person at the Mac is asked every time.",
        &[],
        2,
        biometric,
    ),
    command(
        "memory-warning",
        "",
        "Send the running apps of a simulator a memory warning.",
        &[],
        0,
        memory_warning,
    ),
];

pub fn find(name: &str) -> Option<&'static Step> {
    COMMANDS.iter().find(|step| step.name == name)
}

// MARK: Options

pub const PERMISSION_OPTIONS: &[Opt] = &[
    Opt::value("service", "service", "The permission service."),
    Opt::value("bundle-id", "id", "The app bundle identifier."),
];

pub const APPS_OPTIONS: &[Opt] = &[
    Opt::flag("system", "Include the apps that ship with the OS."),
    Opt::flag(
        "running",
        "Only the apps running now (system apps included), where the device can tell.",
    ),
];

pub const CRASHES_OPTIONS: &[Opt] = &[
    Opt::value(
        "kind",
        "crash|hang|diagnostic|all",
        "Which reports. Default all.",
    ),
    Opt::value(
        "app",
        "name-or-bundle-id",
        "Only this process or bundle id.",
    ),
    Opt::value("limit", "n", "At most this many, 1 to 200. Default 20."),
    Opt::value(
        "wait",
        "seconds",
        "Keep looking until a report newer than this command appears, up to 120 seconds. Default: look once.",
    ),
];

pub const CRASH_OPTIONS: &[Opt] = &[
    Opt::flag("latest", "The newest crash report instead of one by id."),
    Opt::value(
        "app",
        "name-or-bundle-id",
        "With --latest: only this process or bundle id.",
    ),
    Opt::value(
        "wait",
        "seconds",
        "With --latest: keep looking until a crash report newer than this command appears, up to 120 seconds, then read the newest.",
    ),
    Opt::flag(
        "raw",
        "Also the report as the system wrote it, cut at 64 KB.",
    ),
];

pub const LOGS_OPTIONS: &[Opt] = &[
    Opt::value(
        "process",
        "name",
        "Only lines from this process, as the log shows it.",
    ),
    Opt::value(
        "subsystem",
        "id",
        "Only lines from this subsystem, e.g. com.example.app.",
    ),
    Opt::value(
        "text",
        "text",
        "Only lines whose message contains this, ignoring case.",
    ),
    Opt::value(
        "level",
        "debug|info|notice|error|fault",
        "The lowest level. Default notice.",
    ),
    Opt::value(
        "last",
        "seconds",
        "How far back to look, 1 to 86400. Default 300.",
    ),
    Opt::value(
        "limit",
        "n",
        "At most this many of the newest lines, 1 to 1000. Default 100.",
    ),
];

pub const LANGUAGE_OPTIONS: &[Opt] = &[Opt::value(
    "region",
    "code",
    "The region as a country code such as FR. Dates, numbers and currency follow it.",
)];

pub const PUSH_OPTIONS: &[Opt] = &[
    Opt::value("title", "text", "Alert title, instead of a payload."),
    Opt::value("subtitle", "text", "Alert subtitle."),
    Opt::value("body", "text", "Alert body."),
    Opt::value("badge", "count", "Badge number."),
    Opt::value(
        "sound",
        "name",
        "Sound name; default plays the standard one.",
    ),
];

pub const LOCATION_OPTIONS: &[Opt] = &[
    Opt::value(
        "speed",
        "m/s",
        "route: speed in metres per second. Default 10; walking is about 1.4.",
    ),
    Opt::value(
        "file",
        "file",
        "route: read the points from this file (- for stdin), as latitude,longitude words.",
    ),
];

pub const STATUS_BAR_OPTIONS: &[Opt] = &[
    Opt::value("time", "time", "The time shown, for example 9:41."),
    Opt::value(
        "data-network",
        "name",
        "The data network beside the signal bars, for example wifi, lte or 5g.",
    ),
    Opt::value("wifi-mode", "mode", "searching, failed or active."),
    Opt::value("wifi-bars", "0-3", "Wi-Fi signal bars."),
    Opt::value(
        "cellular-mode",
        "mode",
        "notSupported, searching, failed or active.",
    ),
    Opt::value("cellular-bars", "0-4", "Cellular signal bars."),
    Opt::value("operator", "name", "Carrier name; \"\" shows none."),
    Opt::value(
        "battery-state",
        "state",
        "charging, charged or discharging.",
    ),
    Opt::value("battery-level", "0-100", "Battery percentage."),
];

pub const DEFAULTS_OPTIONS: &[Opt] = &[
    Opt::value(
        "domain",
        "name",
        "Another preference domain of the app, such as an app group.",
    ),
    Opt::value(
        "type",
        "type",
        "set: string, integer, real, bool, date, data, array or dictionary. Default: from the value.",
    ),
];

// MARK: Reading words

/// `200` rather than `200.0` when the number is whole, so what the tool receives reads as typed.
pub fn number_value(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9.0e15 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

pub fn number(text: &str, what: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{what} must be a number, not \"{text}\""))
}

pub fn whole(text: &str, what: &str) -> Result<u64, String> {
    text.trim()
        .parse::<u64>()
        .map_err(|_| format!("{what} must be a whole number, not \"{text}\""))
}

pub fn opt_number(p: &Parsed, name: &str) -> Result<Option<Value>, String> {
    p.value(name)
        .map(|v| number(v, &format!("--{name}")).map(number_value))
        .transpose()
}

pub fn opt_whole(p: &Parsed, name: &str) -> Result<Option<Value>, String> {
    p.value(name)
        .map(|v| whole(v, &format!("--{name}")).map(|n| json!(n)))
        .transpose()
}

pub fn set(args: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        args.insert(key.into(), value);
    }
}

pub fn set_text(args: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    set(args, key, value.map(|v| json!(v)));
}

pub fn set_flag(args: &mut Map<String, Value>, key: &str, on: bool) {
    if on {
        args.insert(key.into(), json!(true));
    }
}

pub fn positional<'a>(p: &'a Parsed, index: usize, what: &str) -> Result<&'a str, String> {
    p.positionals
        .get(index)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {what}"))
}

/// `volume-up`, `Volume Up` and `volume_up` are the same name.
pub fn snake(words: &[String]) -> String {
    words.join("_").to_lowercase().replace(['-', ' '], "_")
}

pub fn at_most(p: &Parsed, count: usize) -> Result<(), String> {
    match p.positionals.get(count) {
        Some(word) => Err(format!("unexpected argument \"{word}\"")),
        None => Ok(()),
    }
}

/// Each action of a command takes some of its options; one it does not take is a mistake, not
/// ignored.
pub fn only(p: &Parsed, options: &[Opt], action: &str, allowed: &[&str]) -> Result<(), String> {
    for option in options {
        let given = p.value(option.long).is_some() || p.has(option.long);
        if given && !allowed.contains(&option.long) {
            return Err(format!("--{} does not apply to {action}", option.long));
        }
    }
    Ok(())
}

/// The text of `source`: standard input for `-`, else the file there.
pub fn read_source(source: &str) -> Result<String, String> {
    if source == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .map_err(|e| format!("could not read UTF-8 text from stdin: {e}"))?;
        Ok(text)
    } else {
        std::fs::read_to_string(source).map_err(|e| format!("could not read {source}: {e}"))
    }
}

fn step(tool: &'static str, args: Map<String, Value>) -> Built {
    Ok((tool, args))
}

// MARK: The commands

pub fn permissions(p: &Parsed) -> Built {
    let action = positional(p, 0, "permission action (grant, revoke, reset or list)")?;
    let mut args = Map::new();
    if action == "list" {
        if p.value("service").is_some() || p.positionals.len() > 2 {
            return Err("permissions list accepts only a bundle identifier".into());
        }
        let bundle = p.positionals.get(1).map(String::as_str);
        if bundle.is_some() && p.value("bundle-id").is_some() {
            return Err("give the bundle identifier once".into());
        }
        set_text(&mut args, "bundle_id", p.value("bundle-id").or(bundle));
        return step("list_app_permissions", args);
    }
    let change = PermissionChange::from_name(action).ok_or("use grant, revoke, reset or list")?;
    let mut values = p.positionals[1..].iter().map(String::as_str);
    let service = p
        .value("service")
        .or_else(|| values.next())
        .ok_or("missing permission service")?;
    let service = PrivacyService::from_name(service)
        .ok_or_else(|| format!("unknown permission service {service}"))?;
    let bundle = p.value("bundle-id").or_else(|| values.next());
    if values.next().is_some() {
        return Err("unexpected extra permission argument".into());
    }
    if bundle.is_none() && change != PermissionChange::Reset {
        return Err("grant and revoke require an app bundle identifier".into());
    }
    set_text(&mut args, "action", Some(change.as_str()));
    set_text(&mut args, "service", Some(service.as_str()));
    set_text(&mut args, "bundle_id", bundle);
    step("set_app_permission", args)
}

pub fn memory_warning(_: &Parsed) -> Built {
    step("simulate_memory_warning", Map::new())
}

pub fn device_settings(p: &Parsed) -> Built {
    let mut args = Map::new();
    match p.positionals.first().map_or("get", String::as_str) {
        "get" => {
            at_most(p, 1)?;
            step("get_device_settings", args)
        }
        "set" => {
            let setting = positional(p, 1, "setting (`get` lists them)")?;
            let value = positional(p, 2, "value")?;
            at_most(p, 3)?;
            let setting = snake(std::slice::from_ref(&setting.to_owned()));
            // `half-open` is the tool's `half_open`; other values keep their own spelling.
            let value = if setting == "posture" {
                snake(std::slice::from_ref(&value.to_owned()))
            } else {
                value.to_owned()
            };
            args.insert("setting".into(), json!(setting));
            args.insert("value".into(), json!(value));
            step("set_device_setting", args)
        }
        other => Err(format!("unknown action \"{other}\"; use get or set")),
    }
}

pub fn apps_with_running(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_flag(&mut args, "include_system", p.has("system"));
    set_flag(&mut args, "running_only", p.has("running"));
    step("list_apps", args)
}

pub fn bundle(p: &Parsed) -> Result<Map<String, Value>, String> {
    let mut args = Map::new();
    args.insert("bundle_id".into(), json!(positional(p, 0, "bundle id")?));
    Ok(args)
}

pub fn uninstall(p: &Parsed) -> Built {
    step("uninstall_app", bundle(p)?)
}

pub fn foreground(_: &Parsed) -> Built {
    step("get_foreground_app", Map::new())
}

pub fn crashes(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_text(&mut args, "kind", p.value("kind"));
    set_text(&mut args, "app", p.value("app"));
    set(&mut args, "limit", opt_whole(p, "limit")?);
    set(&mut args, "wait_seconds", opt_whole(p, "wait")?);
    step("list_crash_reports", args)
}

pub fn crash(p: &Parsed) -> Built {
    let mut args = Map::new();
    if p.has("latest") {
        if !p.positionals.is_empty() {
            return Err("give a report id or --latest, not both".into());
        }
        args.insert("latest".into(), json!(true));
        set_text(&mut args, "app", p.value("app"));
        set(&mut args, "wait_seconds", opt_whole(p, "wait")?);
    } else {
        if p.value("app").is_some() || p.value("wait").is_some() {
            return Err("--app and --wait go with --latest".into());
        }
        args.insert(
            "id".into(),
            json!(positional(p, 0, "report id (see `crashes`), or --latest")?),
        );
    }
    set_flag(&mut args, "raw", p.has("raw"));
    step("read_crash_report", args)
}

pub fn logs(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_text(&mut args, "process", p.value("process"));
    set_text(&mut args, "subsystem", p.value("subsystem"));
    set_text(&mut args, "text", p.value("text"));
    set_text(&mut args, "level", p.value("level"));
    set(&mut args, "last_seconds", opt_whole(p, "last")?);
    set(&mut args, "limit", opt_whole(p, "limit")?);
    step("read_logs", args)
}

/// `fr_FR` and `pt-BR` name a language and a region; `fr` and `zh-Hans` name a language only.
fn is_locale(text: &str) -> bool {
    match text.rfind(['_', '-']) {
        Some(at) => {
            let tail = &text[at + 1..];
            tail.len() == 2 && tail.chars().all(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

pub fn language(p: &Parsed) -> Built {
    let mut args = Map::new();
    match (p.positionals.first(), p.value("region")) {
        (Some(text), region) if is_locale(text) => {
            if region.is_some() {
                return Err(
                    "give a locale such as fr_FR, or a language and --region, not both".into(),
                );
            }
            args.insert("locale".into(), json!(text));
        }
        (Some(text), region) => {
            args.insert("language".into(), json!(text));
            set_text(&mut args, "region", region);
        }
        (None, Some(region)) => {
            args.insert("region".into(), json!(region));
        }
        (None, None) => {
            return Err("missing language (fr), locale (fr_FR) or --region (FR)".into());
        }
    }
    step("set_device_language", args)
}

/// `latitude,longitude` in degrees.
fn coordinate(latitude: &str, longitude: &str) -> Result<Value, String> {
    Ok(json!({
        "latitude": number_value(number(latitude, "latitude")?),
        "longitude": number_value(number(longitude, "longitude")?),
    }))
}

fn coordinate_pair(text: &str) -> Result<Value, String> {
    let (latitude, longitude) = text
        .split_once(',')
        .ok_or_else(|| format!("\"{text}\" is not latitude,longitude, for example 51.5,-0.12"))?;
    coordinate(latitude, longitude)
}

pub fn location(p: &Parsed) -> Built {
    let action = positional(p, 0, "action: set, clear or route")?;
    match action {
        "set" => {
            only(p, LOCATION_OPTIONS, "location set", &[])?;
            let first = positional(p, 1, "latitude and longitude")?;
            let place = if first.contains(',') {
                at_most(p, 2)?;
                coordinate_pair(first)?
            } else {
                at_most(p, 3)?;
                coordinate(first, positional(p, 2, "longitude")?)?
            };
            let Value::Object(args) = place else {
                return Err("latitude and longitude are needed".into());
            };
            step("set_location", args)
        }
        "clear" => {
            only(p, LOCATION_OPTIONS, "location clear", &[])?;
            at_most(p, 1)?;
            step("clear_location", Map::new())
        }
        "route" => {
            let mut words: Vec<String> = p.positionals[1..].to_vec();
            if let Some(source) = p.value("file") {
                if !words.is_empty() {
                    return Err("give the points or --file, not both".into());
                }
                words = read_source(source)?
                    .split(|c: char| c.is_whitespace() || c == ';')
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            if words.len() < 2 {
                return Err("a route needs at least two points as latitude,longitude".into());
            }
            let points: Vec<Value> = words
                .iter()
                .map(|word| coordinate_pair(word))
                .collect::<Result<_, _>>()?;
            let mut args = Map::new();
            args.insert("points".into(), Value::Array(points));
            set(&mut args, "speed", opt_number(p, "speed")?);
            step("play_route", args)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use set, clear or route"
        )),
    }
}

/// Whether a lone argument of `push` is the payload rather than the app to notify.
fn looks_like_payload(text: &str) -> bool {
    text == "-"
        || text.trim_start().starts_with('{')
        || text.ends_with(".json")
        || text.ends_with(".apns")
        || Path::new(text).is_file()
}

/// A notification payload: JSON written out, a file, or `-` for standard input.
fn payload(source: &str) -> Result<Value, String> {
    let text = if source.trim_start().starts_with('{') {
        source.to_owned()
    } else {
        read_source(source)?
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(object @ Value::Object(_)) => Ok(object),
        Ok(_) => Err("the payload must be a JSON object with an \"aps\" object".into()),
        Err(e) => Err(format!("the payload is not valid JSON: {e}")),
    }
}

pub fn push(p: &Parsed) -> Built {
    let mut alert = Map::new();
    set_text(&mut alert, "title", p.value("title"));
    set_text(&mut alert, "subtitle", p.value("subtitle"));
    set_text(&mut alert, "body", p.value("body"));
    let mut aps = Map::new();
    if !alert.is_empty() {
        aps.insert("alert".into(), Value::Object(alert));
    }
    set(&mut aps, "badge", opt_whole(p, "badge")?);
    set_text(&mut aps, "sound", p.value("sound"));
    let (bundle, body) = if aps.is_empty() {
        match p.positionals.as_slice() {
            [bundle, source] => (Some(bundle.as_str()), payload(source)?),
            [source] if looks_like_payload(source) => (None, payload(source)?),
            [] | [_] => {
                return Err(
                    "missing payload: a JSON file, JSON, - for stdin, or --title and --body".into(),
                );
            }
            [_, _, extra, ..] => return Err(format!("unexpected argument \"{extra}\"")),
        }
    } else {
        if p.positionals.len() > 1 {
            return Err("give a payload or --title, --body, --badge and --sound, not both".into());
        }
        let bundle = positional(p, 0, "bundle id")?;
        (Some(bundle), json!({"aps": aps}))
    };
    let mut args = Map::new();
    args.insert("payload".into(), body);
    set_text(&mut args, "bundle_id", bundle);
    step("send_push_notification", args)
}

pub fn status_bar(p: &Parsed) -> Built {
    let action = positional(p, 0, "action: clean, set or clear")?;
    at_most(p, 1)?;
    let mut args = Map::new();
    match action {
        "clear" => {
            only(p, STATUS_BAR_OPTIONS, "status-bar clear", &[])?;
            step("clear_status_bar", args)
        }
        "clean" | "set" => {
            set_flag(&mut args, "clean", action == "clean");
            set_text(&mut args, "time", p.value("time"));
            set_text(&mut args, "data_network", p.value("data-network"));
            set_text(&mut args, "wifi_mode", p.value("wifi-mode"));
            set(&mut args, "wifi_bars", opt_whole(p, "wifi-bars")?);
            set_text(&mut args, "cellular_mode", p.value("cellular-mode"));
            set(&mut args, "cellular_bars", opt_whole(p, "cellular-bars")?);
            set_text(&mut args, "operator_name", p.value("operator"));
            set_text(&mut args, "battery_state", p.value("battery-state"));
            set(&mut args, "battery_level", opt_whole(p, "battery-level")?);
            if args.is_empty() {
                return Err("say what to show, for example --time 9:41, or use clean".into());
            }
            step("set_status_bar", args)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use clean, set or clear"
        )),
    }
}

pub fn keychain(p: &Parsed) -> Built {
    let action = positional(p, 0, "action: reset")?;
    if action != "reset" {
        return Err(format!("unknown action \"{action}\"; use reset"));
    }
    at_most(p, 1)?;
    step("reset_keychain", Map::new())
}

pub fn biometric(p: &Parsed) -> Built {
    let sensor = match positional(p, 0, "sensor")? {
        "face-id" | "faceid" | "face_id" => "face_id",
        "touch-id" | "touchid" | "touch_id" => "touch_id",
        _ => return Err("use face-id or touch-id".into()),
    };
    let action = positional(p, 1, "action")?;
    if !matches!(action, "enroll" | "unenroll" | "match" | "nonmatch") {
        return Err("use enroll, unenroll, match or nonmatch".into());
    }
    step(
        "simulate_biometric",
        Map::from_iter([
            ("sensor".into(), json!(sensor)),
            ("action".into(), json!(action)),
        ]),
    )
}

pub fn incoming_call(p: &Parsed) -> Built {
    let first = positional(p, 0, "phone number")?;
    let (action, number) = if matches!(first, "ring" | "end") {
        at_most(p, 2)?;
        (first, positional(p, 1, "phone number")?)
    } else {
        at_most(p, 1)?;
        ("ring", first)
    };
    step(
        "incoming_call",
        Map::from_iter([
            ("action".into(), json!(action)),
            ("number".into(), json!(number)),
        ]),
    )
}

pub fn sms(p: &Parsed) -> Built {
    let number = positional(p, 0, "phone number it comes from")?;
    positional(p, 1, "message text")?;
    step(
        "incoming_sms",
        Map::from_iter([
            ("number".into(), json!(number)),
            ("text".into(), json!(p.positionals[1..].join(" "))),
        ]),
    )
}

pub fn defaults(p: &Parsed) -> Built {
    let bundle = positional(p, 0, "bundle id")?;
    let action = p.positionals.get(1).map_or("get", String::as_str);
    let mut args = Map::new();
    args.insert("bundle_id".into(), json!(bundle));
    set_text(&mut args, "domain", p.value("domain"));
    match action {
        "get" => {
            only(p, DEFAULTS_OPTIONS, "defaults get", &["domain"])?;
            at_most(p, 3)?;
            set_text(&mut args, "key", p.positionals.get(2).map(String::as_str));
            step("get_user_defaults", args)
        }
        "set" => {
            let key = positional(p, 2, "key")?;
            let raw = positional(p, 3, "value")?;
            at_most(p, 4)?;
            let kind = p.value("type");
            // Text, a date and base64 data stay as typed; anything else is read as JSON when it
            // is JSON (true, 3, 1.5, [1,2]) and as text when it is not.
            let value = if matches!(kind, Some("string" | "date" | "data")) {
                json!(raw)
            } else {
                serde_json::from_str(raw).unwrap_or_else(|_| json!(raw))
            };
            args.insert("key".into(), json!(key));
            args.insert("value".into(), value);
            set_text(&mut args, "type", kind);
            step("set_user_default", args)
        }
        "delete" => {
            only(p, DEFAULTS_OPTIONS, "defaults delete", &["domain"])?;
            let key = positional(p, 2, "key")?;
            at_most(p, 3)?;
            args.insert("key".into(), json!(key));
            step("delete_user_default", args)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use get, set or delete"
        )),
    }
}

pub fn timezone(p: &Parsed) -> Built {
    let zone = positional(p, 0, "time zone")?;
    step(
        "set_time_zone",
        Map::from_iter([("zone".into(), json!(zone))]),
    )
}
