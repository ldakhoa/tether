//! The settings of a Mac that serves its devices: `tether serve`, and this Mac's side of
//! `tether hub serve --join`.
//!
//! Each setting is an option, an environment variable and a key of `serve-settings.json` in the
//! Mac's state folder, and comes from the first of these that gives it, else its default. This
//! command reads the file and hands the daemon options; the daemon checks the values again and
//! never opens the file. No tool and no hub can read or change it: it is this Mac's own.
//!
//! The command line of a disposable worker ([`is_worker`]) says all of what it offers, so a setting
//! made for the ordinary Mac cannot change it. From the variables and the file it takes only what
//! protects the Mac it runs on, and the tier its emulator starts with ([`PROTECT_KEYS`]).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::mac::{self, ALL, NONE, Tiers};
use tether_hub_link::settings::{
    Apply, Config, Configured, Given, Lock, Lookup, Setting, SettingsFile, Source, write_json,
};
use tether_hub_link::{admission, sessions};

use crate::mac_capacity as capacity;
use crate::serve::{ComponentInstalls, Request};

/// The file's name. The daemon keeps the app-like settings of the same folder in `Settings.json`,
/// which is the same file as `settings.json` on most Mac volumes.
pub const FILE: &str = "serve-settings.json";
/// The lock two `config` commands take in turn.
const LOCK: &str = "serve-settings.lock";

/// The most devices `offer` names, and the longest name of one.
const MAX_OFFERS: usize = 64;
const MAX_OFFER_LENGTH: usize = 128;

/// Services `slim-disable` may name: those the slim tier leaves off and a Slim Simulator still
/// runs. The daemon has the same list (`SimulatorSlimBoot.optionalServices`), and a test compares
/// the two.
pub const OPTIONAL_SERVICES: &[&str] = &[
    "amsaccountsd",
    "amsengagementd",
    "appstored",
    "apsd",
    "assetsd",
    "calaccessd",
    "chronod",
    "contactsd",
    "financed",
    "itunesstored",
    "linkd",
    "liveactivitiesd",
    "navd",
    "passd",
    "security.cloudkeychainproxy3",
    "storebookkeeperd",
    "storekitd",
    "swcd",
];

/// Services no start turns off, with why.
const NEEDED_SERVICES: &[(&str, &str)] = &[
    ("sharingd", "the share sheet needs it"),
    ("assistantd", "dictation needs it"),
    ("gamed", "starting an app under a UI test waits for it"),
    ("SpringBoard", "the simulator has no Home Screen without it"),
    ("backboardd", "Tether's touches go through it"),
    ("testmanagerd", "UI tests need it"),
];

/// Every setting, in the order `config list` shows them.
pub const TABLE: &[Setting] = &[
    Setting::new(
        "platforms",
        Some("TETHER_SERVE_PLATFORMS"),
        ALL,
        Apply::Restart,
        "Whose devices this Mac serves: all, ios or android. The other platform's tools are not started.",
        |text, label| one_of(text, label, &[ALL, "ios", "android"]),
    ),
    Setting::new(
        "offer",
        Some("TETHER_SERVE_OFFER"),
        ALL,
        Apply::Restart,
        "The only devices anyone can see or use, by name or ID, separated by commas; or all.",
        |text, label| offers(text, label).map(drop),
    ),
    Setting::new(
        "virtual-devices",
        Some("TETHER_SERVE_VIRTUAL_DEVICES"),
        ALL,
        Apply::Restart,
        "Which virtual devices this Mac offers: all, ios (simulators), android (emulators) or none.",
        |text, label| one_of(text, label, &[ALL, "ios", "android", NONE]),
    ),
    Setting::new(
        "tags",
        Some("TETHER_SERVE_TAGS"),
        NONE,
        Apply::Restart,
        "Tags a hub shows on every device of this Mac and matches requests against, at most 16; or none.",
        check_tags,
    ),
    Setting::new(
        "ios-tags",
        Some("TETHER_SERVE_IOS_TAGS"),
        NONE,
        Apply::Restart,
        "More tags for this Mac's simulators; or none.",
        check_tags,
    ),
    Setting::new(
        "android-tags",
        Some("TETHER_SERVE_ANDROID_TAGS"),
        NONE,
        Apply::Restart,
        "More tags for this Mac's Android emulators; or none.",
        check_tags,
    ),
    Setting::new(
        "service-tiers",
        Some("TETHER_SERVE_SERVICE_TIERS"),
        ALL,
        Apply::Restart,
        "The service tiers a start may ask for on this Mac: stock, lean and slim, or all.",
        |text, label| Tiers::parse(text, label).map(drop),
    ),
    Setting::new(
        "service-tier",
        Some("TETHER_SERVE_SERVICE_TIER"),
        "stock",
        Apply::Restart,
        "The service tier of a simulator start that names none: stock, lean or slim.",
        |text, label| mac::parse_tier(text, label).map(drop),
    ),
    Setting::new(
        "android-service-tier",
        Some("TETHER_SERVE_ANDROID_SERVICE_TIER"),
        capacity::OFF,
        Apply::Restart,
        "The service tier of an Android emulator's start that names none: stock, lean or slim. Off: emulators keep their apps, and no request may choose a tier for one.",
        |text, label| one_of(text, label, &[capacity::OFF, "stock", "lean", "slim"]),
    ),
    Setting::new(
        "slim-keep",
        Some("TETHER_SERVE_SLIM_KEEP"),
        NONE,
        Apply::Restart,
        "Features that stay on in every lean or slim start on this Mac, named as --keep does; or none.",
        |text, label| match text.trim() {
            NONE => Ok(()),
            _ => ServiceTier::parse_keep(text, label).map(drop),
        },
    ),
    Setting::new(
        "slim-disable",
        Some("TETHER_SERVE_SLIM_DISABLE"),
        NONE,
        Apply::Restart,
        "Services also left off in slim starts on this Mac; or none. A feature that is kept wins.",
        check_disabled,
    ),
    Setting::new(
        "watching",
        Some("TETHER_SERVE_WATCHING"),
        "on",
        Apply::Restart,
        "Whether anyone may open a live view of this Mac's devices. Off: a device can still be held and used.",
        on_off,
    ),
    Setting::new(
        "simulator-window",
        Some("TETHER_SERVE_SIMULATOR_WINDOW"),
        "off",
        Apply::Restart,
        "Whether Simulator.app opens, behind other windows, for a simulator that Tether starts.",
        on_off,
    ),
    Setting::new(
        "real-devices",
        Some("TETHER_SERVE_REAL_DEVICES"),
        "auto",
        Apply::Restart,
        "Whether this Mac's real devices are served: on, off, or auto (on, and off once it joins a hub).",
        |text, label| one_of(text, label, &["on", "off", "auto"]),
    ),
    Setting::new(
        "device-sound",
        Some("TETHER_SERVE_DEVICE_SOUND"),
        "off",
        Apply::Restart,
        "Whether a browser hears the device it shows.",
        on_off,
    ),
    Setting::new(
        "session-grace",
        Some("TETHER_SERVE_SESSION_GRACE"),
        "5m",
        Apply::Restart,
        "How long a device waits for its person after they leave, 10s to 24h. A hub's setting wins.",
        |text, label| sessions::parse_grace(text, label).map(drop),
    ),
    Setting::new(
        "load-limit",
        Some("TETHER_SERVE_LOAD_LIMIT"),
        "80",
        Apply::Restart,
        "Above this percentage of processor or memory use no free device is handed out; or off. A hub's setting wins.",
        |text, label| admission::parse_load_limit(text, label).map(drop),
    )
    .number(),
    Setting::new(
        "agent-devices",
        Some("TETHER_SERVE_AGENT_DEVICES"),
        "auto",
        Apply::Restart,
        "How many devices agents may keep started on this Mac, 1 to 64, or auto. Wins over a hub's setting.",
        |text, label| admission::parse_agent_devices(text, label).map(drop),
    )
    .number(),
    Setting::new(
        "ios-devices",
        Some("TETHER_SERVE_IOS_DEVICES"),
        "off",
        Apply::Restart,
        "How many simulators may run on this Mac, whoever started them, 1 to 64; or off.",
        |text, label| capacity::check_count(text, label, 64),
    ),
    Setting::new(
        "android-devices",
        Some("TETHER_SERVE_ANDROID_DEVICES"),
        "off",
        Apply::Restart,
        "How many Android emulators may run on this Mac, whoever started them, 1 to 64; or off.",
        |text, label| capacity::check_count(text, label, 64),
    ),
    Setting::new(
        "running-devices",
        Some("TETHER_SERVE_RUNNING_DEVICES"),
        "off",
        Apply::Restart,
        "How many simulators and emulators may run on this Mac together, 1 to 64; or off.",
        |text, label| capacity::check_count(text, label, 64),
    ),
    Setting::new(
        "device-weight",
        Some("TETHER_SERVE_DEVICE_WEIGHT"),
        capacity::WEIGHTS,
        Apply::Restart,
        "What each kind of device counts in agent-devices, 0.25 to 16 in steps of 0.25.",
        capacity::check_weights,
    ),
    Setting::new(
        "device-memory",
        Some("TETHER_SERVE_DEVICE_MEMORY"),
        capacity::MEMORY,
        Apply::Restart,
        "The memory a running device of each kind is counted with. It matters with reserve-memory.",
        capacity::check_memory,
    ),
    Setting::new(
        "reserve-memory",
        Some("TETHER_SERVE_RESERVE_MEMORY"),
        "off",
        Apply::Restart,
        "Memory the devices leave free: no start when their estimated memory would exceed the rest; or off.",
        |text, label| capacity::check_reserve(text, label, tether_hub_link::load::physical_memory()),
    ),
    Setting::new(
        "existing-simulators",
        Some("TETHER_SERVE_EXISTING_SIMULATORS"),
        "off",
        Apply::Restart,
        "Tether creates no simulator when this Mac has so many, 1 to 256; or off.",
        |text, label| capacity::check_count(text, label, 256),
    ),
    Setting::new(
        "existing-emulators",
        Some("TETHER_SERVE_EXISTING_EMULATORS"),
        "off",
        Apply::Restart,
        "Tether creates no Android emulator when this Mac has so many, 1 to 256; or off.",
        |text, label| capacity::check_count(text, label, 256),
    ),
    Setting::new(
        "starts-at-once",
        Some("TETHER_SERVE_STARTS_AT_ONCE"),
        "1",
        Apply::Restart,
        "How many devices may start at the same time on a Mac with device sessions, 1 to 4.",
        |text, label| capacity::check_number(text, label, 4),
    ),
    Setting::new(
        "ios-start-timeout",
        Some("TETHER_SERVE_IOS_START_TIMEOUT"),
        "auto",
        Apply::Restart,
        "How long a simulator's start may take, 30s to 15m; or auto, a time for each stage.",
        capacity::check_start_timeout,
    ),
    Setting::new(
        "slim-start-timeout",
        Some("TETHER_SERVE_SLIM_START_TIMEOUT"),
        "auto",
        Apply::Restart,
        "How long a simulator's lean or slim start may take, 30s to 15m; or auto.",
        capacity::check_start_timeout,
    ),
    Setting::new(
        "android-start-timeout",
        Some("TETHER_SERVE_ANDROID_START_TIMEOUT"),
        "auto",
        Apply::Restart,
        "How long an Android emulator's start may take, 30s to 15m; or auto.",
        capacity::check_start_timeout,
    ),
    Setting::new(
        "create-timeout",
        Some("TETHER_SERVE_CREATE_TIMEOUT"),
        "2m",
        Apply::Restart,
        "How long creating or copying a simulator may take, 30s to 15m.",
        capacity::check_timeout,
    ),
    Setting::new(
        "command-timeout",
        Some("TETHER_SERVE_COMMAND_TIMEOUT"),
        capacity::OFF,
        Apply::Restart,
        "The longest one command on a device may take, 10s to 30m; or off. A tool's own shorter limit stays, and starting, creating and building have their own.",
        capacity::check_command_timeout,
    ),
    Setting::new(
        "ios-fps",
        Some("TETHER_IOS_FPS"),
        capacity::AUTO,
        Apply::Restart,
        "The most frames per second a browser gets of iPhones and iPads, 1 to 60; or auto, as many as it asks for.",
        capacity::check_fps,
    ),
    Setting::new(
        "ios-max-size",
        Some("TETHER_IOS_MAX_SIZE"),
        capacity::AUTO,
        Apply::Restart,
        "The longest side in pixels a browser gets of iPhones and iPads, 160 to 16384; off for no limit; or auto, the limit for every device.",
        capacity::check_max_size,
    ),
    Setting::new(
        "android-fps",
        Some("TETHER_ANDROID_FPS"),
        capacity::AUTO,
        Apply::Restart,
        "The most frames per second a browser gets of Android devices, 1 to 60; or auto, 30 through a hub.",
        capacity::check_fps,
    ),
    Setting::new(
        "android-max-size",
        Some("TETHER_ANDROID_MAX_SIZE"),
        capacity::AUTO,
        Apply::Restart,
        "The longest side in pixels a browser gets of Android devices, 160 to 16384; off for no limit; or auto, the limit for every device.",
        capacity::check_max_size,
    ),
    Setting::new(
        "adb",
        Some("TETHER_SERVE_ADB"),
        capacity::AUTO,
        Apply::Restart,
        "The adb this Mac uses for real Android devices, as an absolute path; or auto, the first that runs here.",
        capacity::check_adb,
    ),
    Setting::new(
        "android-dns",
        Some("TETHER_SERVE_ANDROID_DNS"),
        capacity::AUTO,
        Apply::Restart,
        "Up to 4 DNS servers, by address, for the Android emulators Tether starts; or auto, what the emulator chooses.",
        capacity::check_dns,
    ),
    Setting::new(
        "android-grpc-port",
        Some("TETHER_SERVE_ANDROID_GRPC_PORT"),
        capacity::AUTO,
        Apply::Restart,
        "The first gRPC port of the Android emulators Tether starts, 1024 to 65535, with the next free port two higher for each further one, up to 30 above it; or auto, a free one.",
        capacity::check_port,
    ),
    Setting::new(
        "idle-shutdown",
        Some("TETHER_SERVE_IDLE_SHUTDOWN"),
        capacity::OFF,
        Apply::Restart,
        "How long a virtual device that Tether started may run while nobody holds, shows or waits for it, 1m to 24h; or off.",
        capacity::check_idle_shutdown,
    ),
    Setting::new(
        "idle-delete",
        Some("TETHER_SERVE_IDLE_DELETE"),
        capacity::OFF,
        Apply::Restart,
        "How long a virtual device that Tether made on this Mac may stay shut down and unused before it is deleted, 10m to 30d; or off. With less than free-disk left, an hour is enough.",
        capacity::check_idle_delete,
    ),
    Setting::new(
        "free-disk",
        Some("TETHER_SERVE_FREE_DISK"),
        "4G",
        Apply::Restart,
        "Disk space this Mac keeps free, 1G to 500G. Below it nothing new fills the disk: no new device, app install, recording or file copy.",
        capacity::check_free_disk,
    ),
    Setting::new(
        "pressure",
        Some("TETHER_SERVE_PRESSURE"),
        "critical",
        Apply::Restart,
        "The macOS memory pressure at which a start waits on a Mac that keeps sessions: off, warn or critical.",
        capacity::check_pressure,
    ),
    Setting::new(
        "warm-pressure",
        Some("TETHER_SERVE_WARM_PRESSURE"),
        "critical",
        Apply::Restart,
        "The same for a device that a disposable worker starts before anyone asks for it. A device started that way and not taken yet is given back at this pressure.",
        capacity::check_pressure,
    ),
    Setting::new(
        "warm-free-memory",
        Some("TETHER_SERVE_WARM_FREE_MEMORY"),
        capacity::OFF,
        Apply::Restart,
        "Memory that must be free before a disposable worker starts a device ahead, in percent from 1 to 90; or off.",
        capacity::check_warm_free_memory,
    ),
    Setting::new(
        "allow-display-sleep",
        Some("TETHER_ALLOW_DISPLAY_SLEEP"),
        "off",
        Apply::Restart,
        "Whether the display may sleep while this Mac is joined to a hub.",
        |text, label| switch(text, label).map(drop),
    ),
    Setting::new(
        ComponentInstalls::INSTALLS,
        Some("TETHER_SERVE_COMPONENT_INSTALLS"),
        "off",
        Apply::Restart,
        "Who may have the hub install iOS runtimes and Android images on this Mac: off, administrators or bookings.",
        |text, label| one_of(text, label, &["off", "administrators", "bookings"]),
    ),
    Setting::new(
        ComponentInstalls::ACCEPT,
        Some("TETHER_SERVE_ACCEPT_ANDROID_LICENSES"),
        "off",
        Apply::Restart,
        "Whether Tether accepts, in your name, the licenses such an Android image asks for.",
        on_off,
    ),
];

/// The settings that say what a Mac offers and how much runs on it. They came with the file, and a
/// disposable worker, which serves one device it made itself, refuses them as options.
pub const OFFER_KEYS: &[&str] = &[
    "platforms",
    "offer",
    "virtual-devices",
    "tags",
    "ios-tags",
    "android-tags",
    "service-tiers",
    "service-tier",
    "slim-keep",
    "slim-disable",
    "watching",
    "simulator-window",
    "ios-devices",
    "android-devices",
    "running-devices",
    "device-weight",
    "device-memory",
    "reserve-memory",
    "existing-simulators",
    "existing-emulators",
    "starts-at-once",
    "ios-start-timeout",
    "slim-start-timeout",
    "android-start-timeout",
    "create-timeout",
    "command-timeout",
    "ios-fps",
    "ios-max-size",
    "android-fps",
    "android-max-size",
    "adb",
    "android-dns",
    "android-grpc-port",
    "idle-shutdown",
    "idle-delete",
];

/// The settings that keep the Mac itself working. A disposable worker fills the same disk and memory
/// as any other device, so it takes these too, with the tier its emulator starts with.
pub const PROTECT_KEYS: &[&str] = &[
    "free-disk",
    "pressure",
    "warm-pressure",
    "warm-free-memory",
    "android-service-tier",
];

/// Settings whose variables are older than the file. The daemon always ignored a wrong one, so a wrong
/// one stops no start.
const PICTURE_KEYS: &[&str] = &["ios-fps", "ios-max-size", "android-fps", "android-max-size"];

pub static SETTINGS: SettingsFile = SettingsFile {
    name: FILE,
    program: "tether",
    reader: "tether serve",
    table: TABLE,
    together,
};

/// Whether the daemon reads the variable of this setting itself. It inherits the variable, so an
/// option that asks for the default has to reach it as well.
fn is_read_as_variable(key: &str) -> bool {
    key == "adb" || PICTURE_KEYS.contains(&key)
}

fn one_of(text: &str, label: &str, words: &[&str]) -> Result<(), String> {
    if words.contains(&text) {
        return Ok(());
    }
    let (last, rest) = words.split_last().unwrap_or((&"", &[]));
    Err(format!("{label} expects {} or {last}", rest.join(", ")))
}

fn on_off(text: &str, label: &str) -> Result<(), String> {
    one_of(text, label, &["on", "off"])
}

/// `allow-display-sleep` keeps the words its variable took before there was a file.
fn switch(text: &str, label: &str) -> Result<bool, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Ok(true),
        "off" | "0" | "false" | "no" => Ok(false),
        _ => Err(format!("{label} expects on or off")),
    }
}

fn check_tags(text: &str, label: &str) -> Result<(), String> {
    mac::parse_tags(text, label).map(drop)
}

/// The names of `offer`; none when it is `all`.
fn offers(text: &str, label: &str) -> Result<Vec<String>, String> {
    if text.trim() == ALL {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = Vec::new();
    for name in mac::entries(text) {
        if name.is_empty()
            || name.starts_with('-')
            || name == ALL
            || name.chars().count() > MAX_OFFER_LENGTH
            || name.chars().any(char::is_control)
        {
            return Err(format!(
                "{label} expects device names or IDs separated by commas, or all. Use the ID of a device whose name has a comma, starts with a hyphen or is longer than {MAX_OFFER_LENGTH} characters"
            ));
        }
        if !names.iter().any(|other| other == name) {
            names.push(name.to_owned());
        }
    }
    if names.len() > MAX_OFFERS {
        return Err(format!("{label} takes at most {MAX_OFFERS} devices"));
    }
    Ok(names)
}

fn check_disabled(text: &str, label: &str) -> Result<(), String> {
    if text.trim() == NONE {
        return Ok(());
    }
    let mut seen = Vec::new();
    for name in mac::entries(text) {
        let bare = name.strip_prefix("com.apple.").unwrap_or(name);
        if seen.contains(&bare) {
            return Err(format!("{label} names {bare} twice"));
        }
        seen.push(bare);
        if let Some((_, why)) = NEEDED_SERVICES.iter().find(|(needed, _)| *needed == bare) {
            return Err(format!("{label} cannot turn off {bare}: {why}"));
        }
        if !OPTIONAL_SERVICES.contains(&bare) {
            return Err(format!(
                "{label} does not take “{}”. It takes {}, or none",
                bare.chars()
                    .take(64)
                    .filter(|c| !c.is_control())
                    .collect::<String>(),
                OPTIONAL_SERVICES.join(", ")
            ));
        }
    }
    Ok(())
}

/// The settings that are only right together.
fn together(lookup: Lookup) -> Result<(), String> {
    let Some((tiers, label)) = lookup("service-tiers") else {
        return Ok(());
    };
    let accepted = Tiers::parse(&tiers, &label)?;
    if let Some((tier, given)) = lookup("android-service-tier")
        && tier.trim() != capacity::OFF
        && !accepted.accepts(tier.trim())
    {
        return Err(format!("{given} is {tier}, which {label} leaves out"));
    }
    let (tier, given) = match lookup("service-tier") {
        Some((tier, label)) => (tier, Some(label)),
        None => ("stock".to_owned(), None),
    };
    if accepted.accepts(tier.trim()) {
        return Ok(());
    }
    Err(match given {
        Some(given) => format!("{given} is {tier}, which {label} leaves out"),
        None => format!(
            "{label} leaves out stock, which a start that names no tier gets. Set service-tier to {}",
            accepted.names().join(" or ")
        ),
    })
}

/// Whether the request makes a disposable worker: a device of its own that it deletes afterwards.
pub fn is_worker(request: &Request) -> bool {
    request.fleet_simulator.is_some()
        || request.fleet_emulator.is_some()
        || request.fleet_worker_pool.is_some()
}

/// The state folder whose settings count: the one the options name, else the Mac's own. None for a
/// demo without a folder of its own, which starts the same on every Mac.
pub fn folder(request: &Request, variable: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(folder) = &request.state_dir {
        return Some(PathBuf::from(folder));
    }
    if request.demo {
        return None;
    }
    tether_service::Home::from_environment(variable).map(|home| home.default_mac_state())
}

/// What the options of `request` say, by key.
fn options(request: &Request) -> BTreeMap<&'static str, String> {
    let mut given = request.settings.clone();
    let mut add = |key: &'static str, value: Option<String>| {
        if let Some(value) = value {
            given.insert(key, value);
        }
    };
    let word = |on: bool| if on { "on" } else { "off" }.to_owned();
    add("platforms", request.android_only.then(|| "android".into()));
    add("real-devices", request.real_devices.map(word));
    add("device-sound", request.device_sound.map(word));
    add(
        "session-grace",
        request.session_grace.map(|s| format!("{s}s")),
    );
    add("load-limit", request.load_limit.clone());
    add(
        "agent-devices",
        request.agent_devices.map(|count| count.to_string()),
    );
    add(
        "allow-display-sleep",
        request.allow_display_sleep.then(|| word(true)),
    );
    add(
        ComponentInstalls::INSTALLS,
        request.components.installs.clone(),
    );
    add(
        ComponentInstalls::ACCEPT,
        request.components.accept_licenses.then(|| word(true)),
    );
    given
}

/// What options and variables give, with where each comes from. An empty variable gives nothing.
fn given(request: &Request, variable: &dyn Fn(&str) -> Option<String>) -> Given {
    let options = options(request);
    TABLE
        .iter()
        .filter_map(|setting| {
            if let Some(text) = options.get(setting.key) {
                return Some((setting.key, (text.clone(), Source::Option)));
            }
            let mut text = variable(setting.variable?)?.trim().to_owned();
            if text.is_empty() {
                return None;
            }
            // This variable is older than the file, and any other word always meant no.
            if setting.key == "allow-display-sleep" && switch(&text, setting.key).is_err() {
                text = "off".into();
            }
            if PICTURE_KEYS.contains(&setting.key) && (setting.check)(&text, setting.key).is_err() {
                return None;
            }
            Some((setting.key, (text, Source::Variable)))
        })
        .collect()
}

/// `request` with every setting it leaves open filled in from the variables and the file, and lines
/// to print about settings that do not count for it.
pub fn resolve(
    request: &Request,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Result<(Request, Vec<String>), String> {
    if is_worker(request) {
        if let Some(key) = OFFER_KEYS
            .iter()
            .find(|key| request.settings.contains_key(*key))
        {
            return Err(format!(
                "--{key} is for a Mac that serves its own devices. A disposable worker offers the one device it makes"
            ));
        }
        return protect(request, variable);
    }
    let file = match folder(request, variable) {
        Some(folder) => SETTINGS.read(&folder)?,
        None => BTreeMap::new(),
    };
    let given = given(request, variable);
    let lookup = |key: &str| find(key, &given, &file);
    for setting in TABLE {
        if let Some((text, label)) = lookup(setting.key) {
            (setting.check)(&text, &label)?;
        }
    }
    together(&lookup)?;
    apply(request, &lookup, &given)
}

/// The value of `key` and the name of where it comes from: an option, a variable or the file.
fn find(key: &str, given: &Given, file: &BTreeMap<String, String>) -> Option<(String, String)> {
    if let Some((text, source)) = given.get(key) {
        let label = match source {
            Source::Variable => SETTINGS
                .find(key)
                .and_then(|setting| setting.variable)
                .unwrap_or(key)
                .to_owned(),
            _ => format!("--{key}"),
        };
        return Some((text.clone(), label));
    }
    file.get(key)
        .map(|text| (text.clone(), SETTINGS.label(key)))
}

/// A disposable worker's request with what protects the Mac filled in. The rest of the file is not
/// for a worker, so nothing in it stops one.
fn protect(
    request: &Request,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Result<(Request, Vec<String>), String> {
    let file = match folder(request, variable) {
        Some(folder) => SETTINGS.read_keys(&folder, PROTECT_KEYS)?,
        None => BTreeMap::new(),
    };
    let given = given(request, variable);
    let mut request = request.clone();
    for key in PROTECT_KEYS {
        if let Some(setting) = SETTINGS.find(key)
            && let Some((text, label)) = find(key, &given, &file)
        {
            (setting.check)(&text, &label)?;
            request.settings.insert(setting.key, text.trim().to_owned());
        }
    }
    Ok((request, Vec::new()))
}

/// Puts the values into the request. They are valid; what is checked here is whether they go with
/// the rest of the command.
fn apply(
    request: &Request,
    lookup: Lookup,
    given: &Given,
) -> Result<(Request, Vec<String>), String> {
    let mut request = request.clone();
    let mut notes = Vec::new();
    let is_option = |key: &str| matches!(given.get(key), Some((_, Source::Option)));
    let mut settings = BTreeMap::new();
    for key in OFFER_KEYS.iter().chain(PROTECT_KEYS) {
        let Some(setting) = SETTINGS.find(key) else {
            continue;
        };
        if let Some((text, _)) = lookup(key)
            && (text != setting.default
                || *key == "service-tier"
                || is_read_as_variable(key) && is_option(key))
        {
            settings.insert(setting.key, text.trim().to_owned());
        }
    }
    if let Some((platforms, label)) = lookup("platforms") {
        request.android_only = platforms == "android";
        if request.android_only && request.device_set.is_some() {
            return Err(format!(
                "--device-set applies to iOS simulators, and {label} serves Android devices only"
            ));
        }
        if platforms == "ios" && !request.boot_avds.is_empty() {
            return Err(format!(
                "--boot-avd starts an Android emulator, and {label} serves Apple devices only"
            ));
        }
        // `--android-only` says it to the daemon.
        if request.android_only {
            settings.remove("platforms");
        }
    }
    if let Some((names, label)) = lookup("offer") {
        // One spelling, so that the daemon's own check sees what was checked here.
        let names = offers(&names, &label)?;
        if !names.is_empty() {
            settings.insert("offer", names.join(","));
        }
    }
    request.settings = settings;
    if let Some((text, label)) = lookup("simulator-window")
        && text == "on"
        && request.device_set.is_some()
    {
        return Err(format!(
            "{label} opens Simulator.app, which shows the simulators of the default device set, and --device-set names another; use one of them"
        ));
    }

    if let Some((text, label)) = lookup("real-devices") {
        request.real_devices = match text.as_str() {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        };
        if request.fleet_agent_access && request.real_devices == Some(true) {
            if is_option("real-devices") {
                return Err("--fleet-agent-access cannot be combined with --real-devices".into());
            }
            request.real_devices = None;
            notes.push(format!(
                "{label} is on and does not count here: with --fleet-agent-access this Mac never offers its real devices."
            ));
        }
    }
    if let Some((text, _)) = lookup("device-sound") {
        request.device_sound = Some(text == "on");
    }
    if let Some((text, label)) = lookup("watching")
        && text == "off"
    {
        if request.screen_previews {
            return Err(format!(
                "--screen-previews shows this Mac's devices on the fleet page, and {label} is off so that nobody sees them live; use one of them"
            ));
        }
        if request.fleet_agent_screen {
            return Err(format!(
                "--fleet-agent-screen shows an agent's program the device it holds, and {label} is off so that nobody sees one live; use one of them"
            ));
        }
    }
    if let Some((text, label)) = lookup("session-grace") {
        request.session_grace = Some(sessions::parse_grace(&text, &label)?.as_secs());
    }
    if let Some((text, label)) = lookup("load-limit") {
        request.load_limit = Some(
            admission::parse_load_limit(&text, &label)?
                .map_or_else(|| "off".to_owned(), |percent| percent.to_string()),
        );
    }
    if let Some((text, label)) = lookup("agent-devices") {
        request.agent_devices = admission::parse_agent_devices(&text, &label)?;
    }
    if let Some((text, label)) = lookup("allow-display-sleep") {
        // It is about staying awake for a hub, and says nothing about a Mac without one.
        request.allow_display_sleep = switch(&text, &label)? && request.hub.is_some();
    }
    let mut components = ComponentInstalls {
        installs: lookup(ComponentInstalls::INSTALLS).map(|(text, _)| text),
        accept_licenses: lookup(ComponentInstalls::ACCEPT).is_some_and(|(text, _)| text == "on"),
    };
    if request.hub.is_none() || request.demo {
        // Both are about what a hub may do. As options they were refused already.
        components = ComponentInstalls::default();
    } else if !components.on() {
        if is_option(ComponentInstalls::ACCEPT) {
            return Err(
                "--accept-android-licenses needs --component-installs administrators or bookings"
                    .into(),
            );
        }
        components = ComponentInstalls::default();
    }
    request.components = components;
    Ok((request, notes))
}

/// `tether serve config …`.
pub fn run(
    config: &Config,
    request: &Request,
    variable: &dyn Fn(&str) -> Option<String>,
    restart: &dyn Fn(&Path) -> Option<String>,
    out: &mut impl io::Write,
) -> Result<(), String> {
    let Some(folder) = folder(request, variable) else {
        return Err("Give this Mac's state folder with --state-dir.".into());
    };
    let given = given(request, variable);
    Configured {
        file: &SETTINGS,
        folder: &folder,
        given: &given,
        update: &|change| {
            tether_service::files::private_folder(&folder)?;
            let _lock = Lock::take(&folder.join(LOCK))
                .map_err(|error| format!("Could not lock {}: {error}.", folder.display()))?;
            SETTINGS
                .update_locked(
                    &folder,
                    |values| {
                        change(values);
                        Ok(())
                    },
                    write_json,
                )
                .map(drop)
        },
        applies: &|_| match restart(&folder) {
            Some(command) => format!("It counts from the next start: {command}"),
            None => "It counts from the next start of tether serve.".into(),
        },
        unused: "No start uses the file yet",
    }
    .run(config, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A state folder and an environment for one test.
    struct Bench {
        folder: tempfile::TempDir,
        variables: BTreeMap<&'static str, String>,
    }

    impl Bench {
        fn new() -> Self {
            Self {
                folder: tempfile::tempdir().unwrap(),
                variables: BTreeMap::new(),
            }
        }

        fn request(&self) -> Request {
            Request {
                state_dir: Some(self.folder.path().to_string_lossy().into_owned()),
                web: true,
                ..Request::default()
            }
        }

        fn config(&self, words: &[&str]) -> Result<String, String> {
            let mut out = Vec::new();
            run(
                &Config::parse(words).unwrap(),
                &self.request(),
                &|name| self.variables.get(name).cloned(),
                &|_| None,
                &mut out,
            )
            .map(|()| String::from_utf8(out).unwrap())
        }

        fn resolve(&self, request: &Request) -> Result<(Request, Vec<String>), String> {
            resolve(request, &|name| self.variables.get(name).cloned())
        }

        /// The value the daemon gets for `key`, or its default.
        fn value(&self, request: &Request, key: &str) -> String {
            let (resolved, _) = self.resolve(request).unwrap();
            let on = |on: bool| if on { "on" } else { "off" }.to_owned();
            match key {
                "platforms" if resolved.android_only => "android".into(),
                "real-devices" => resolved.real_devices.map_or("auto".into(), on),
                "device-sound" => resolved.device_sound.map_or("off".into(), on),
                "session-grace" => resolved.session_grace.unwrap_or(300).to_string(),
                "load-limit" => resolved.load_limit.unwrap_or("80".into()),
                "agent-devices" => resolved
                    .agent_devices
                    .map_or("auto".into(), |count| count.to_string()),
                "allow-display-sleep" => on(resolved.allow_display_sleep),
                "component-installs" => resolved.components.installs.unwrap_or("off".into()),
                "accept-android-licenses" => on(resolved.components.accept_licenses),
                _ => resolved
                    .settings
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| SETTINGS.find(key).unwrap().default.into()),
            }
        }
    }

    /// For each key three values that differ from its default and from each other where the
    /// setting has that many, as the file, the variable and the option give them.
    fn samples() -> Vec<(&'static str, [&'static str; 3])> {
        vec![
            ("platforms", ["ios", "android", "ios"]),
            ("offer", ["Test iPhone", "Test iPad", "Test Pixel"]),
            ("virtual-devices", ["ios", "android", "none"]),
            ("tags", ["one", "two", "three,four"]),
            ("ios-tags", ["one", "two", "three"]),
            ("android-tags", ["one", "two", "three"]),
            ("service-tiers", ["stock", "stock,lean", "stock,slim"]),
            ("service-tier", ["lean", "slim", "stock"]),
            ("android-service-tier", ["lean", "slim", "stock"]),
            ("slim-keep", ["push", "siri", "news,push"]),
            ("slim-disable", ["apsd", "swcd", "navd"]),
            ("watching", ["off", "on", "off"]),
            ("simulator-window", ["on", "off", "on"]),
            ("real-devices", ["on", "off", "on"]),
            ("device-sound", ["on", "off", "on"]),
            ("session-grace", ["60", "120", "180"]),
            ("load-limit", ["50", "60", "off"]),
            ("agent-devices", ["2", "3", "4"]),
            ("ios-devices", ["2", "3", "64"]),
            ("android-devices", ["2", "3", "64"]),
            ("running-devices", ["2", "3", "64"]),
            ("device-weight", ["android=3", "slim=0.5", "ios=16"]),
            ("device-memory", ["ios=2G", "slim=0.5G", "android=6G"]),
            ("reserve-memory", ["1G", "1.5G", "0"]),
            ("existing-simulators", ["2", "3", "256"]),
            ("existing-emulators", ["2", "3", "256"]),
            ("starts-at-once", ["2", "3", "4"]),
            ("ios-start-timeout", ["30s", "2m", "15m"]),
            ("slim-start-timeout", ["30s", "2m", "15m"]),
            ("android-start-timeout", ["30s", "2m", "15m"]),
            ("create-timeout", ["30s", "3m", "15m"]),
            ("command-timeout", ["30m", "2m", "10s"]),
            ("ios-fps", ["24", "30", "60"]),
            ("ios-max-size", ["720", "1280", "off"]),
            ("android-fps", ["24", "30", "60"]),
            ("android-max-size", ["720", "1280", "off"]),
            ("adb", ["/opt/one/adb", "/opt/two/adb", "/opt/three/adb"]),
            (
                "android-dns",
                ["192.0.2.53", "192.0.2.53,192.0.2.54", "2001:db8::53"],
            ),
            ("android-grpc-port", ["8554", "9000", "65535"]),
            ("idle-shutdown", ["1m", "2h", "24h"]),
            ("idle-delete", ["10m", "12h", "30d"]),
            ("free-disk", ["1G", "20G", "500G"]),
            ("pressure", ["warn", "off", "critical"]),
            ("warm-pressure", ["warn", "off", "critical"]),
            ("warm-free-memory", ["20", "35", "off"]),
            ("allow-display-sleep", ["on", "off", "on"]),
            ("component-installs", ["administrators", "bookings", "off"]),
            ("accept-android-licenses", ["on", "off", "on"]),
        ]
    }

    fn with_option(mut request: Request, key: &'static str, value: &str) -> Request {
        match key {
            "real-devices" => request.real_devices = Some(value == "on"),
            "device-sound" => request.device_sound = Some(value == "on"),
            "session-grace" => request.session_grace = value.parse().ok(),
            "load-limit" => request.load_limit = Some(value.into()),
            "agent-devices" => request.agent_devices = value.parse().ok(),
            "allow-display-sleep" => request.allow_display_sleep = value == "on",
            "component-installs" => request.components.installs = Some(value.into()),
            "accept-android-licenses" => request.components.accept_licenses = value == "on",
            _ => {
                request.settings.insert(key, value.into());
            }
        }
        request
    }

    #[test]
    fn every_setting_comes_from_its_option_then_its_variable_then_the_file() {
        let samples = samples();
        assert_eq!(
            samples.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            TABLE.iter().map(|setting| setting.key).collect::<Vec<_>>(),
            "every setting has a sample"
        );
        for (key, [file, variable, option]) in samples {
            let mut bench = Bench::new();
            let mut request = Request {
                hub: Some("https://fleet.example.com".into()),
                ..bench.request()
            };
            if key == "accept-android-licenses" {
                // Without installations there is nothing to accept.
                request.components.installs = Some("administrators".into());
            }
            let setting = SETTINGS.find(key).unwrap();
            let default = if key == "session-grace" {
                "300"
            } else {
                setting.default
            };
            assert_eq!(bench.value(&request, key), default, "{key} by default");
            bench.config(&["set", key, file]).unwrap();
            assert_eq!(bench.value(&request, key), file, "{key} from the file");
            bench
                .variables
                .insert(setting.variable.unwrap(), variable.into());
            assert_eq!(
                bench.value(&request, key),
                variable,
                "{key} from its variable"
            );
            let request = with_option(request, key, option);
            assert_eq!(bench.value(&request, key), option, "{key} from its option");
        }
    }

    #[test]
    fn a_wrong_value_is_refused_wherever_it_comes_from() {
        let long = "x".repeat(MAX_OFFER_LENGTH + 1);
        let many = (0..=MAX_OFFERS)
            .map(|n| format!("d{n}"))
            .collect::<Vec<_>>()
            .join(",");
        for (key, values) in [
            ("platforms", vec!["", "watch", "ios,android"]),
            (
                "offer",
                vec!["", "a,,b", "-a", "a,all", "a\nb", &long, &many],
            ),
            ("virtual-devices", vec!["", "yes"]),
            ("tags", vec!["", "CI", "a b", "a,a", "a,none"]),
            ("ios-tags", vec!["", "-a"]),
            ("android-tags", vec!["", "é"]),
            ("service-tiers", vec!["", "fast", "slim,slim"]),
            ("service-tier", vec!["", "all", "reduced"]),
            ("android-service-tier", vec!["", "all", "on"]),
            ("slim-keep", vec!["", "com.apple.apsd", "push,push"]),
            (
                "slim-disable",
                vec!["", "launchd", "gamed", "com.apple.sharingd"],
            ),
            ("watching", vec!["", "yes"]),
            ("simulator-window", vec!["", "yes"]),
            ("real-devices", vec!["", "yes"]),
            ("device-sound", vec!["", "loud"]),
            ("session-grace", vec!["", "9s", "25h"]),
            ("load-limit", vec!["", "0", "100", "-5"]),
            ("agent-devices", vec!["", "0", "65"]),
            ("ios-devices", vec!["", "0", "65", "+2", "auto"]),
            ("android-devices", vec!["", "0", "65"]),
            ("running-devices", vec!["", "0", "65"]),
            (
                "device-weight",
                vec![
                    "",
                    "2",
                    "ios=0",
                    "ios=0.3",
                    "ios=16.25",
                    "ios=1,ios=2",
                    "watch=1",
                    "ios=1,",
                ],
            ),
            (
                "device-memory",
                vec!["", "4G", "ios=1", "ios=0.1G", "ios=1G,ios=2G", "off"],
            ),
            ("reserve-memory", vec!["", "8", "-1G", "1048577G"]),
            ("existing-simulators", vec!["", "0", "257"]),
            ("existing-emulators", vec!["", "0", "257"]),
            ("starts-at-once", vec!["", "0", "5", "off"]),
            ("ios-start-timeout", vec!["", "29s", "16m", "off"]),
            ("slim-start-timeout", vec!["", "29s", "16m"]),
            ("android-start-timeout", vec!["", "29s", "16m"]),
            ("create-timeout", vec!["", "29s", "16m", "auto"]),
            ("command-timeout", vec!["", "9s", "31m", "0", "soon"]),
            ("ios-fps", vec!["", "0", "61", "off", "29.97"]),
            ("ios-max-size", vec!["", "159", "16385", "-1", "1280x720"]),
            ("android-fps", vec!["", "0", "61", "off", "29.97"]),
            (
                "android-max-size",
                vec!["", "159", "16385", "-1", "1280x720"],
            ),
            ("adb", vec!["", "adb", "./adb", "~/adb", "off"]),
            (
                "android-dns",
                vec![
                    "",
                    "dns.example.com",
                    "192.0.2.1,",
                    "192.0.2.1,192.0.2.1",
                    "0.0.0.0",
                    "192.0.2.1,192.0.2.2,192.0.2.3,192.0.2.4,192.0.2.5",
                ],
            ),
            (
                "android-grpc-port",
                vec!["", "1023", "65536", "off", "+9000"],
            ),
            ("idle-shutdown", vec!["", "59s", "25h", "1d1h", "auto"]),
            ("idle-delete", vec!["", "9m", "31d", "0", "auto"]),
            ("free-disk", vec!["", "0", "4", "0.5G", "501G", "off"]),
            ("pressure", vec!["", "on", "high", "4", "warning"]),
            ("warm-pressure", vec!["", "on", "high", "4", "warning"]),
            ("warm-free-memory", vec!["", "0", "91", "20G", "-5", "1.5"]),
            ("allow-display-sleep", vec!["", "maybe"]),
            ("component-installs", vec!["", "on", "everyone"]),
            ("accept-android-licenses", vec!["", "yes"]),
        ] {
            let setting = SETTINGS.find(key).unwrap();
            for value in values {
                let bench = Bench::new();
                let error = bench.config(&["set", key, value]).unwrap_err();
                assert!(error.contains(key), "{key} {value:?}: {error}");
                assert!(!SETTINGS.path(bench.folder.path()).exists());
                if value.trim().is_empty() {
                    continue;
                }
                let mut bench = Bench::new();
                bench
                    .variables
                    .insert(setting.variable.unwrap(), value.into());
                if key == "allow-display-sleep" {
                    assert_eq!(bench.value(&bench.request(), key), "off");
                    continue;
                }
                if PICTURE_KEYS.contains(&key) {
                    let resolved = bench.resolve(&bench.request()).unwrap().0;
                    assert!(resolved.settings.is_empty(), "{key} {value:?}");
                    let bench = Bench::new();
                    write_file(&bench, &serde_json::json!({key: value}));
                    let error = bench.resolve(&bench.request()).unwrap_err();
                    assert!(error.contains(key) && error.contains(FILE), "{error}");
                    continue;
                }
                let error = bench.resolve(&bench.request()).unwrap_err();
                assert!(error.contains(setting.variable.unwrap()), "{error}");
                let bench = Bench::new();
                write_file(&bench, &serde_json::json!({key: value}));
                let error = bench.resolve(&bench.request()).unwrap_err();
                assert!(error.contains(key) && error.contains(FILE), "{error}");
            }
        }
    }

    /// The daemon inherits the variable, so it has to hear that the option does not want it.
    #[test]
    fn an_option_that_asks_for_the_default_picture_reaches_the_daemon() {
        for key in PICTURE_KEYS {
            let mut bench = Bench::new();
            let variable = SETTINGS.find(key).unwrap().variable.unwrap();
            assert!(!variable.starts_with("TETHER_SERVE_"));
            bench.variables.insert(variable, "wrong".into());
            write_file(&bench, &serde_json::json!({*key: "auto"}));
            let request = bench.request();
            assert!(bench.resolve(&request).unwrap().0.settings.is_empty());
            let request = with_option(request, key, "auto");
            assert_eq!(bench.resolve(&request).unwrap().0.settings[key], "auto");
        }
        let mut bench = Bench::new();
        bench
            .variables
            .insert("TETHER_SERVE_ADB", "/opt/adb".into());
        let request = with_option(bench.request(), "adb", "auto");
        assert_eq!(bench.resolve(&request).unwrap().0.settings["adb"], "auto");
    }

    #[test]
    fn the_first_emulator_port_goes_with_several_emulators() {
        let bench = Bench::new();
        bench.config(&["set", "android-devices", "3"]).unwrap();
        bench.config(&["set", "android-grpc-port", "9000"]).unwrap();
        let settings = bench.resolve(&bench.request()).unwrap().0.settings;
        assert_eq!(settings["android-devices"], "3");
        assert_eq!(settings["android-grpc-port"], "9000");
    }

    fn write_file(bench: &Bench, settings: &serde_json::Value) {
        write_json(
            &SETTINGS.path(bench.folder.path()),
            &serde_json::json!({"version": 1, "settings": settings}),
        )
        .unwrap();
    }

    #[test]
    fn a_file_with_an_unknown_key_or_a_secret_stops_the_start() {
        for key in [
            "speed",
            "hub",
            "hub-token",
            "allow",
            "run-goal",
            "browser-microphone",
            "browser-network-capture",
            "browser-saved-passcodes",
        ] {
            let bench = Bench::new();
            assert!(
                bench
                    .config(&["set", key, "x"])
                    .unwrap_err()
                    .contains("There is no setting")
            );
            write_file(&bench, &serde_json::json!({key: "x"}));
            let error = bench.resolve(&bench.request()).unwrap_err();
            assert!(
                error.contains(&format!("there is no setting “{key}”")),
                "{error}"
            );
        }
    }

    #[test]
    fn the_file_is_private_and_config_shows_where_a_value_comes_from() {
        let mut bench = Bench::new();
        let said = bench.config(&["set", "tags", "ci,gpu"]).unwrap();
        assert!(said.contains("next start of tether serve"), "{said}");
        let path = SETTINGS.path(bench.folder.path());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            bench.config(&["path"]).unwrap().trim(),
            path.to_str().unwrap()
        );
        assert_eq!(bench.config(&["get", "tags"]).unwrap().trim(), "ci,gpu");
        bench.variables.insert("TETHER_SERVE_TAGS", "lab".into());
        let list = bench.config(&["list"]).unwrap();
        let row = list.lines().find(|line| line.starts_with("tags ")).unwrap();
        assert!(row.contains("lab") && row.contains("variable"), "{row}");
        assert!(list.contains("ci,gpu in serve-settings.json is hidden by the variable"));
        bench.variables.clear();
        bench.config(&["check"]).unwrap();
        bench.config(&["unset", "tags"]).unwrap();
        assert_eq!(bench.config(&["get", "tags"]).unwrap().trim(), "none");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            bench
                .resolve(&bench.request())
                .unwrap_err()
                .contains("chmod 600")
        );
    }

    #[test]
    fn a_change_names_the_command_that_restarts_the_service() {
        let bench = Bench::new();
        let mut out = Vec::new();
        run(
            &Config::parse(&["set", "watching", "off"]).unwrap(),
            &bench.request(),
            &|_| None,
            &|_| Some("tether service restart mac".into()),
            &mut out,
        )
        .unwrap();
        let said = String::from_utf8(out).unwrap();
        assert!(said.contains("tether service restart mac"), "{said}");
    }

    #[test]
    fn the_default_tier_is_one_of_the_accepted_tiers() {
        let bench = Bench::new();
        let error = bench
            .config(&["set", "service-tiers", "lean,slim"])
            .unwrap_err();
        assert!(
            error.contains("Set service-tier to lean or slim"),
            "{error}"
        );
        bench.config(&["set", "service-tier", "lean"]).unwrap();
        bench
            .config(&["set", "service-tiers", "lean,slim"])
            .unwrap();
        let mut request = bench.request();
        request.settings.insert("service-tier", "stock".into());
        let error = bench.resolve(&request).unwrap_err();
        assert!(
            error.contains(
                "--service-tier is stock, which service-tiers in serve-settings.json leaves out"
            ),
            "{error}"
        );
        // An emulator's tier is one of them too, and off is none.
        let mut request = bench.request();
        request
            .settings
            .insert("android-service-tier", "stock".into());
        let error = bench.resolve(&request).unwrap_err();
        assert!(
            error.contains(
                "--android-service-tier is stock, which service-tiers in serve-settings.json leaves out"
            ),
            "{error}"
        );
        for allowed in ["slim", "off"] {
            request
                .settings
                .insert("android-service-tier", allowed.into());
            assert!(bench.resolve(&request).is_ok(), "{allowed}");
        }
    }

    #[test]
    fn a_disposable_worker_takes_only_what_protects_the_mac_from_the_file_and_the_variables() {
        for (key, [file, variable, _]) in samples() {
            let mut bench = Bench::new();
            bench.config(&["set", key, file]).unwrap();
            bench.variables.insert(
                SETTINGS.find(key).unwrap().variable.unwrap(),
                variable.into(),
            );
            for worker in [
                Request {
                    fleet_simulator: Some("type@runtime".into()),
                    ..bench.request()
                },
                Request {
                    fleet_emulator: Some("profile@image".into()),
                    ..bench.request()
                },
                Request {
                    fleet_worker_pool: Some("/tmp/pool".into()),
                    ..bench.request()
                },
            ] {
                let mut expected = worker.clone();
                if PROTECT_KEYS.contains(&key) {
                    expected.settings.insert(key, variable.into());
                }
                assert_eq!(
                    bench.resolve(&worker).unwrap(),
                    (expected, Vec::new()),
                    "{key}"
                );
                if OFFER_KEYS.contains(&key) {
                    let mut asked = worker;
                    asked.settings.insert(key, file.into());
                    let error = bench.resolve(&asked).unwrap_err();
                    assert!(error.contains(&format!("--{key}")), "{error}");
                } else if PROTECT_KEYS.contains(&key) {
                    let mut asked = worker;
                    asked.settings.insert(key, file.into());
                    assert_eq!(bench.resolve(&asked).unwrap().0.settings[key], file);
                }
            }
            // Even with a file that would stop an ordinary Mac.
            write_file(&bench, &serde_json::json!({"unknown": "x"}));
            let worker = Request {
                fleet_simulator: Some("type@runtime".into()),
                ..bench.request()
            };
            assert!(bench.resolve(&worker).is_ok());
        }
    }

    #[test]
    fn a_disposable_worker_reads_the_file_where_no_variable_says_more() {
        let mut bench = Bench::new();
        bench.config(&["set", "warm-pressure", "warn"]).unwrap();
        bench.config(&["set", "watching", "off"]).unwrap();
        let worker = Request {
            fleet_simulator: Some("type@runtime".into()),
            ..bench.request()
        };
        let (resolved, notes) = bench.resolve(&worker).unwrap();
        assert_eq!(
            resolved.settings,
            BTreeMap::from([("warm-pressure", "warn".to_owned())])
        );
        assert!(notes.is_empty());
        bench
            .variables
            .insert("TETHER_SERVE_WARM_PRESSURE", "high".into());
        let error = bench.resolve(&worker).unwrap_err();
        assert!(error.contains("TETHER_SERVE_WARM_PRESSURE"), "{error}");
    }

    /// What a hub may install is this Mac's choice, so an `off` on the command line wins over the
    /// file, and nothing is left over where no hub is.
    #[test]
    fn component_installs_need_a_hub_and_off_wins_over_the_file() {
        let bench = Bench::new();
        bench
            .config(&["set", "accept-android-licenses", "on"])
            .unwrap();
        let joined = Request {
            hub: Some("https://fleet.example.com".into()),
            ..bench.request()
        };
        let components = |request: &Request| bench.resolve(request).map(|(r, _)| r.components);
        // Accepting licenses alone allows nothing.
        assert_eq!(components(&joined).unwrap(), ComponentInstalls::default());

        bench
            .config(&["set", "component-installs", "administrators"])
            .unwrap();
        assert_eq!(
            components(&joined).unwrap(),
            ComponentInstalls {
                installs: Some("administrators".into()),
                accept_licenses: true,
            }
        );
        let mut off = joined.clone();
        off.components.installs = Some("off".into());
        assert_eq!(components(&off).unwrap(), ComponentInstalls::default());
        off.components.accept_licenses = true;
        let error = components(&off).unwrap_err();
        assert!(error.contains("--component-installs"), "{error}");

        for alone in [
            bench.request(),
            Request {
                demo: true,
                ..joined
            },
        ] {
            assert_eq!(components(&alone).unwrap(), ComponentInstalls::default());
        }
    }

    #[test]
    fn settings_that_do_not_go_with_the_command_are_refused_or_left_out() {
        let bench = Bench::new();
        bench.config(&["set", "real-devices", "on"]).unwrap();
        bench.config(&["set", "allow-display-sleep", "on"]).unwrap();
        // Without a hub there is nothing to stay awake for.
        assert!(
            !bench
                .resolve(&bench.request())
                .unwrap()
                .0
                .allow_display_sleep
        );
        let agents = Request {
            hub: Some("https://fleet.example.com".into()),
            fleet_agent_access: true,
            ..bench.request()
        };
        let (resolved, notes) = bench.resolve(&agents).unwrap();
        assert_eq!(resolved.real_devices, None);
        assert!(resolved.allow_display_sleep);
        assert_eq!(notes.len(), 1);

        bench.config(&["set", "platforms", "ios"]).unwrap();
        let boots = Request {
            boot_avds: vec!["Test_Pixel".into()],
            ..bench.request()
        };
        assert!(bench.resolve(&boots).unwrap_err().contains("--boot-avd"));
        // The option of the command wins over the file.
        let android = Request {
            android_only: true,
            ..boots
        };
        let (resolved, _) = bench.resolve(&android).unwrap();
        assert!(resolved.android_only && resolved.settings.is_empty());
        bench.config(&["set", "platforms", "android"]).unwrap();
        let set = Request {
            device_set: Some("/tmp/set".into()),
            ..bench.request()
        };
        assert!(bench.resolve(&set).unwrap_err().contains("--device-set"));
    }

    #[test]
    fn a_demo_reads_no_file_unless_it_is_given_a_folder() {
        let demo = Request {
            demo: true,
            ..Request::default()
        };
        let home = |name: &str| (name == "HOME").then(|| "/Users/someone".to_owned());
        assert_eq!(folder(&demo, home), None);
        assert_eq!(
            folder(&Request::default(), home).unwrap(),
            Path::new("/Users/someone/Library/Application Support/Tether/standalone")
        );
        assert!(resolve(&demo, &home).is_ok());
    }

    /// The daemon checks every value again, so each key must be an option it knows, and each of its
    /// options for a setting must be a key here.
    #[test]
    fn the_daemon_takes_every_setting_and_the_same_services() {
        let options = include_str!(
            "../../../../Packages/TetherDaemon/Sources/TetherDaemonCore/DaemonOptions.swift"
        );
        for setting in TABLE {
            assert!(
                options.contains(&format!("case \"--{}\"", setting.key)),
                "tether-daemon has no --{}",
                setting.key
            );
        }
        let list = |text: &str, from: &str, to: &str| -> Vec<String> {
            let text = &text[text.find(from).unwrap() + from.len()..];
            text[..text.find(to).unwrap()]
                .split('"')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect()
        };
        for (name, keys) in [
            ("offerOptions = [", OFFER_KEYS),
            ("protectOptions = [", PROTECT_KEYS),
        ] {
            let mut theirs = list(options, name, "]");
            let mut ours: Vec<String> = keys.iter().map(|key| format!("--{key}")).collect();
            theirs.sort();
            ours.sort();
            assert_eq!(theirs, ours, "{name}");
        }
        let slim = include_str!(
            "../../../../Packages/TetherSimulator/Sources/TetherSimulator/SimulatorServiceTiers.swift"
        );
        assert_eq!(
            list(slim, "optionalServices: Set<String> = [", "]"),
            OPTIONAL_SERVICES
        );
    }

    #[test]
    fn a_simulator_window_is_off_and_needs_the_default_device_set() {
        let mut bench = Bench::new();
        let other_set = Request {
            device_set: Some("/tmp/set".into()),
            ..bench.request()
        };
        let (resolved, _) = bench.resolve(&bench.request()).unwrap();
        assert!(!resolved.settings.contains_key("simulator-window"));
        assert!(bench.resolve(&other_set).is_ok());

        bench.config(&["set", "simulator-window", "on"]).unwrap();
        let (resolved, _) = bench.resolve(&bench.request()).unwrap();
        assert_eq!(resolved.settings["simulator-window"], "on");
        let refusal = bench.resolve(&other_set).unwrap_err();
        assert!(refusal.contains("--device-set"), "{refusal}");
        // What wins over the file counts here too.
        bench
            .variables
            .insert("TETHER_SERVE_SIMULATOR_WINDOW", "off".into());
        assert!(bench.resolve(&other_set).is_ok());
    }

    #[test]
    fn a_mac_whose_live_views_are_off_offers_no_previews_and_no_screens() {
        let mut bench = Bench::new();
        let previews = Request {
            screen_previews: true,
            ..bench.request()
        };
        assert!(bench.resolve(&previews).unwrap().0.screen_previews);
        bench.config(&["set", "watching", "off"]).unwrap();
        let refusal = bench.resolve(&previews).unwrap_err();
        assert!(refusal.starts_with("--screen-previews"), "{refusal}");
        assert!(refusal.contains("watching"), "{refusal}");
        let screens = Request {
            hub: Some("https://fleet.example.com".into()),
            fleet_agent_access: true,
            fleet_agent_screen: true,
            ..bench.request()
        };
        let refusal = bench.resolve(&screens).unwrap_err();
        assert!(refusal.starts_with("--fleet-agent-screen"), "{refusal}");
        assert!(refusal.contains("watching"), "{refusal}");
        assert!(bench.resolve(&bench.request()).is_ok());
        // What wins over the file counts here too.
        bench.variables.insert("TETHER_SERVE_WATCHING", "on".into());
        assert!(bench.resolve(&previews).is_ok());
        assert!(bench.resolve(&screens).is_ok());
    }

    #[test]
    fn a_service_carries_every_variable() {
        for setting in TABLE {
            let variable = setting.variable.unwrap();
            assert!(
                tether_service::environment::KEPT.contains(&variable),
                "{variable}"
            );
        }
    }
}
