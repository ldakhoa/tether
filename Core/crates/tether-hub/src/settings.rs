//! The hub's settings, described once.
//!
//! [`TABLE`] has one entry for every setting the hub takes. The usage text, the environment, the
//! settings file and `config` all read it, so a new setting is one entry in the table and, when
//! the hub acts on it, one line that reads it.
//!
//! A setting comes from the first of these that gives it: its option (`--lease-max`), its
//! environment variable, `settings.json` in the state folder, its default. The file looks like
//!
//! ```json
//! { "version": 1, "settings": { "lease-max": "2h", "queue-per-mac": 64 } }
//! ```
//!
//! Every value is written as the option takes it: text, or a whole number for a count. The file
//! is private to its owner (0600), written atomically under the folder's lock, and refused when
//! it holds a key the table does not know, a value of the wrong type, or a newer version. The
//! state folder itself cannot be set there, and nothing secret belongs in it.
//!
//! A setting that is [`Apply::Live`] reaches a running hub when the file changes; the others are
//! read once, when the hub starts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tether_components::{Platform, Policy};
use tether_hub_link::settings::SettingsFile;
pub use tether_hub_link::settings::{Apply, Fingerprint, Form, Setting, Source, VERSION};

use crate::admission_command::Program;
pub use crate::components::Allowed;
use crate::store::{Lock, StateDir, write_json};

mod view;
pub(crate) use view::{Closed, write_view};

/// The file in the state folder.
pub const FILE: &str = "settings.json";

/// How the hub's file is read, checked and written: what `tether_hub_link::settings` shares with
/// a Mac's settings.
pub static SETTINGS: SettingsFile = SettingsFile {
    name: FILE,
    program: "tether-hub",
    reader: "the hub",
    table: TABLE,
    together: |value| Limits::from_values(value).map(|_| ()),
};

/// What a starting hub is given of the settings besides the ones `HubConfig` has fields for.
#[derive(Clone, Debug, Default)]
pub struct Applied {
    /// The limits at start.
    pub limits: Limits,
    /// The program that decides on new claims, checked.
    pub program: Option<Arc<Program>>,
    /// The settings an option or a variable gave, by key: the file cannot change them.
    pub pinned: BTreeMap<&'static str, String>,
    /// The ones of these that a variable gave.
    pub variables: BTreeSet<&'static str>,
    /// What the file held at start of the settings nothing else gave, by key.
    pub file: BTreeMap<&'static str, String>,
    /// The settings that differ from their default and are not paths, by key: what `status` shows.
    pub shown: BTreeMap<String, String>,
    /// What the file looked like just before it was read, so a change made after is seen.
    pub seen: Option<Fingerprint>,
}

macro_rules! setting {
    ($key:literal, $variable:expr, $default:literal, $apply:ident, $help:literal, $check:expr $(, $flag:ident $(($($arg:expr),*))?)*) => {
        Setting::new($key, $variable, $default, Apply::$apply, $help, $check)
            $(.$flag($($($arg),*)?))*
    };
}

fn non_empty(text: &str, label: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        Err(format!("{label} needs a value."))
    } else {
        Ok(())
    }
}

fn device_limit(text: &str, label: &str) -> Result<(), String> {
    let (min, max) = DEVICES_PER_ACCOUNT;
    count(text, label, min, max, true).map(|_| ())
}

/// The settings, in the order `config list` and the usage text show them. To add one: add an
/// entry here, then read it where the hub uses it (see `Settings::hub_config` for the ones read
/// at start and [`Limits`] for the ones that change while the hub runs).
pub static TABLE: &[Setting] = &[
    setting!(
        "state-dir",
        Some("TETHER_HUB_STATE_DIR"),
        "$XDG_STATE_HOME/tether-hub, else ~/.local/state/tether-hub",
        Restart,
        "The folder that holds everything the hub keeps. Only an option or a variable sets it.",
        non_empty,
        local,
        path,
        form(Form::Path),
        local_only
    ),
    setting!(
        "listen",
        Some("TETHER_HUB_LISTEN"),
        "127.0.0.1:48640",
        Restart,
        "The address to listen on; a port alone means 127.0.0.1 and that port.",
        |text, label| tether_hub_link::health::listen_address(Some(text))
            .map(|_| ())
            .map_err(|error| format!("{label}: {error}")),
        form(Form::Address),
        local_only
    ),
    setting!(
        "public-origin",
        Some("TETHER_HUB_PUBLIC_ORIGIN"),
        "none: loopback names only",
        Restart,
        "The https:// address people open; required to listen anywhere but loopback.",
        |text, label| {
            crate::origin::Origin::parse(text).map(|_| ()).ok_or_else(|| format!(
            "{label} expects the address people open, such as https://fleet.example.com, without a path."
        ))
        },
        form(Form::Address),
        local_only
    ),
    setting!(
        "https",
        Some("TETHER_HUB_HTTPS"),
        "off",
        Restart,
        "Serve the imported certificate on this loopback or private IP at the public port.",
        |text, label| text
            .trim()
            .parse::<std::net::IpAddr>()
            .map(|_| ())
            .map_err(|_| format!("{label} expects one IP address, such as 127.0.0.1.")),
        form(Form::Address),
        local_only
    ),
    setting!(
        "trusted-proxies",
        Some("TETHER_HUB_TRUSTED_PROXIES"),
        "none",
        Restart,
        "Comma-separated proxy IPs trusted to set X-Forwarded-For and X-Forwarded-Host.",
        |text, label| trusted_proxies(text, label).map(|_| ()),
        form(Form::Address),
        local_only
    ),
    setting!(
        "web-root",
        Some("TETHER_HUB_WEB_ROOT"),
        "web/ beside the bin/ folder the program is in",
        Restart,
        "Tether's browser page, built with `make standalone-web`.",
        non_empty,
        path,
        form(Form::Path),
        local_only
    ),
    setting!(
        "session-grace",
        Some("TETHER_HUB_SESSION_GRACE"),
        "5m",
        Restart,
        "How long a device stays held for a member who went away, from 10s to 24h; the same on every Mac.",
        |text, label| tether_hub_link::sessions::parse_grace(text, label).map(|_| ()),
        form(Form::Span(10, 24 * 3600))
    ),
    setting!(
        "load-limit",
        Some("TETHER_HUB_LOAD_LIMIT"),
        "80",
        Restart,
        "Above this percentage of processor or memory use a Mac hands out no free device, 1 to 99, or off.",
        |text, label| tether_hub_link::admission::parse_load_limit(text, label).map(|_| ()),
        form(Form::Count(1, 99)),
        words(&["off"])
    ),
    setting!(
        "agent-devices",
        Some("TETHER_HUB_AGENT_DEVICES"),
        "auto",
        Restart,
        "How many devices agents may keep started on one Mac, 1 to 64, or auto: half the Mac's memory in GB (1 to 8).",
        |text, label| tether_hub_link::admission::parse_agent_devices(text, label).map(|_| ()),
        form(Form::Count(1, 64)),
        words(&["auto"])
    ),
    setting!(
        "tunnel",
        Some("TETHER_HUB_TUNNEL"),
        "off",
        Restart,
        "A private SSH tunnel settings file: the hub keeps a reverse forward to a server you control, whose HTTPS proxy serves the public origin.",
        non_empty,
        path,
        form(Form::Path),
        local_only
    ),
    setting!(
        "event-days",
        Some("TETHER_HUB_EVENT_DAYS"),
        "30",
        Restart,
        "Days of operational events to keep, 1 to 365, at most 100,000 events.",
        |text, label| crate::operations::event_days(text, label).map(|_| ()),
        number,
        form(Form::Count(1, 365))
    ),
    setting!(
        "usage-days",
        Some("TETHER_HUB_USAGE_DAYS"),
        "90",
        Restart,
        "Days of finished bookings and refusal counts to keep, 1 to 400.",
        |text, label| crate::operations::usage_days(text, label).map(|_| ()),
        number,
        form(Form::Count(1, 400))
    ),
    setting!(
        "log-level",
        Some("TETHER_HUB_LOG_LEVEL"),
        "info",
        Restart,
        "How much the hub writes to its log: error, warn, info or debug.",
        |text, label| crate::operations::LogLevel::parse(text, label).map(|_| ()),
        form(Form::Choice),
        words(&["error", "warn", "info", "debug"])
    ),
    setting!(
        "lease-default",
        Some("TETHER_HUB_LEASE_DEFAULT"),
        "none: a client states its length",
        Live,
        "The length of a booking when a client sends none, 30s up to lease-max.",
        |text, label| span(text, label, LEASE_DEFAULT.0, LEASE_DEFAULT.1).map(|_| ()),
        form(Form::Span(LEASE_DEFAULT.0, LEASE_DEFAULT.1))
    ),
    setting!(
        "lease-max",
        Some("TETHER_HUB_LEASE_MAX"),
        "1h",
        Live,
        "The longest a booking may last, renewals included, 1m to 12h; a Mac's max_lease_seconds still lowers it.",
        |text, label| span(text, label, LEASE_MAX.0, LEASE_MAX.1).map(|_| ()),
        form(Form::Span(LEASE_MAX.0, LEASE_MAX.1))
    ),
    setting!(
        "lease-idle",
        Some("TETHER_HUB_LEASE_IDLE"),
        "5m",
        Live,
        "An agent's hold ends after this long without a request, 30s to 1h.",
        |text, label| span(text, label, LEASE_IDLE.0, LEASE_IDLE.1).map(|_| ()),
        form(Form::Span(LEASE_IDLE.0, LEASE_IDLE.1))
    ),
    setting!(
        "queue-per-mac",
        Some("TETHER_HUB_QUEUE_PER_MAC"),
        "32",
        Live,
        "Requests that may wait for one Mac, 1 to 256.",
        |text, label| count(text, label, QUEUE_PER_MAC.0, QUEUE_PER_MAC.1, false).map(|_| ()),
        number,
        form(Form::Count(QUEUE_PER_MAC.0, QUEUE_PER_MAC.1))
    ),
    setting!(
        "queue-per-account",
        Some("TETHER_HUB_QUEUE_PER_ACCOUNT"),
        "4",
        Live,
        "Requests one account may have waiting for one Mac, 1 to 64.",
        |text, label| count(text, label, QUEUE_PER_ACCOUNT.0, QUEUE_PER_ACCOUNT.1, false)
            .map(|_| ()),
        number,
        form(Form::Count(QUEUE_PER_ACCOUNT.0, QUEUE_PER_ACCOUNT.1))
    ),
    setting!(
        "devices-per-account",
        Some("TETHER_HUB_DEVICES_PER_ACCOUNT"),
        "off",
        Live,
        "Devices the tokens of one account hold at once over all Macs, 1 to 256, or off.",
        device_limit,
        number,
        form(Form::Count(DEVICES_PER_ACCOUNT.0, DEVICES_PER_ACCOUNT.1)),
        words(&["off"])
    ),
    setting!(
        "ios-devices-per-account",
        Some("TETHER_HUB_IOS_DEVICES_PER_ACCOUNT"),
        "off",
        Live,
        "iOS and iPadOS devices one account holds at once over all Macs, 1 to 256, or off.",
        device_limit,
        number,
        form(Form::Count(DEVICES_PER_ACCOUNT.0, DEVICES_PER_ACCOUNT.1)),
        words(&["off"])
    ),
    setting!(
        "android-devices-per-account",
        Some("TETHER_HUB_ANDROID_DEVICES_PER_ACCOUNT"),
        "off",
        Live,
        "Android devices one account holds at once over all Macs, 1 to 256, or off.",
        device_limit,
        number,
        form(Form::Count(DEVICES_PER_ACCOUNT.0, DEVICES_PER_ACCOUNT.1)),
        words(&["off"])
    ),
    setting!(
        "booking-records",
        Some("TETHER_HUB_BOOKING_RECORDS"),
        "1h",
        Live,
        "How long an ended booking and its id are remembered, 1h to 24h.",
        |text, label| span(text, label, BOOKING_RECORDS.0, BOOKING_RECORDS.1).map(|_| ()),
        form(Form::Span(BOOKING_RECORDS.0, BOOKING_RECORDS.1))
    ),
    setting!(
        "booking-records-max",
        Some("TETHER_HUB_BOOKING_RECORDS_MAX"),
        "16384",
        Live,
        "The ended bookings remembered at once, and the booking records of one hour beside which a run can still be closed, 1000 to 100000.",
        |text, label| count(
            text,
            label,
            BOOKING_RECORDS_MAX.0,
            BOOKING_RECORDS_MAX.1,
            false
        )
        .map(|_| ()),
        number,
        form(Form::Count(BOOKING_RECORDS_MAX.0, BOOKING_RECORDS_MAX.1))
    ),
    setting!(
        "inspection-release-wait",
        Some("TETHER_HUB_INSPECTION_RELEASE_WAIT"),
        "10s",
        Live,
        "How long the hub waits for a Mac to say it has let an inspected device go, 1s to 1m.",
        |text, label| span(
            text,
            label,
            INSPECTION_RELEASE_WAIT.0,
            INSPECTION_RELEASE_WAIT.1
        )
        .map(|_| ()),
        form(Form::Span(
            INSPECTION_RELEASE_WAIT.0,
            INSPECTION_RELEASE_WAIT.1
        ))
    ),
    setting!(
        "removed-devices",
        Some("TETHER_HUB_REMOVED_DEVICES"),
        "1h",
        Live,
        "How long a device that left stays listed as recently removed, 1m to 24h, or off.",
        |text, label| removed_devices(text, label).map(|_| ()),
        form(Form::Span(REMOVED_DEVICES.0, REMOVED_DEVICES.1)),
        words(&["off"])
    ),
    setting!(
        "component-installs",
        Some("TETHER_HUB_COMPONENT_INSTALLS"),
        "off",
        Live,
        "Who may have Macs install iOS runtimes and Android images: off, administrators, or bookings (administrators too). Each Mac has its own switch as well.",
        |text, label| component_installs(text, label).map(|_| ()),
        form(Form::Choice),
        words(&["off", "administrators", "bookings"])
    ),
    setting!(
        "component-ios",
        Some("TETHER_HUB_COMPONENT_IOS"),
        "any",
        Live,
        "The iOS versions that may be installed: any, none or a list such as 18,26.0.",
        |text, label| Allowed::parse(Platform::Ios, text, label).map(|_| ()),
        form(Form::List),
        words(&["any", "none"])
    ),
    setting!(
        "component-android",
        Some("TETHER_HUB_COMPONENT_ANDROID"),
        "any",
        Live,
        "The Android API levels that may be installed: any, none or a list such as 34,35:google_apis.",
        |text, label| Allowed::parse(Platform::Android, text, label).map(|_| ()),
        form(Form::List),
        words(&["any", "none"])
    ),
    // No variable: what runs as the hub's user is named only where the operator writes it.
    setting!(
        "admission-command",
        None,
        "off",
        Live,
        "Your own program that decides on each new claim: an absolute path, a JSON list of the path and its arguments, or off.",
        |text, label| admission_command(text, label).map(|_| ()),
        path,
        list,
        form(Form::Program),
        words(&["off"]),
        local_only
    ),
    setting!(
        "admission-timeout",
        Some("TETHER_HUB_ADMISSION_TIMEOUT"),
        "5s",
        Live,
        "How long that program may take, 1s to 1m.",
        |text, label| span(text, label, ADMISSION_TIMEOUT.0, ADMISSION_TIMEOUT.1).map(|_| ()),
        form(Form::Span(ADMISSION_TIMEOUT.0, ADMISSION_TIMEOUT.1))
    ),
    setting!(
        "agents-only-macs",
        Some("TETHER_HUB_AGENTS_ONLY_MACS"),
        "off",
        Live,
        "On: agents get devices only on Macs that serve agents alone. On or off.",
        |text, label| switch(text, label).map(|_| ()),
        form(Form::Flag)
    ),
    setting!(
        "admin-tokens",
        Some("TETHER_HUB_ADMIN_TOKENS"),
        "off",
        Live,
        "On: administrators can make tokens that see and end holds, pause Macs and revoke tokens from another computer. On or off.",
        |text, label| switch(text, label).map(|_| ()),
        form(Form::Flag),
        off_only
    ),
    setting!(
        "cli-logins",
        Some("TETHER_HUB_CLI_LOGINS"),
        "on",
        Live,
        "On: a member can sign in a command line on the fleet page (tether-fleet login --browser). On or off.",
        |text, label| switch(text, label).map(|_| ()),
        form(Form::Flag),
        off_only
    ),
    setting!(
        "web-administration",
        Some("TETHER_HUB_WEB_ADMINISTRATION"),
        "on",
        Live,
        "On: an administrator signed in on the fleet page can change this hub's settings, alerts, launch defaults, pools and sign-in links there, and add and update Macs. On or off.",
        |text, label| switch(text, label).map(|_| ()),
        form(Form::Flag),
        off_only
    ),
    setting!(
        "recording-limit",
        Some("TETHER_HUB_RECORDING_LIMIT"),
        "512",
        Live,
        "The size in MiB at which the page is told to save a browser recording, 64 to 2048.",
        |text, label| count(text, label, RECORDING_LIMIT.0, RECORDING_LIMIT.1, false).map(|_| ()),
        number,
        form(Form::Count(RECORDING_LIMIT.0, RECORDING_LIMIT.1))
    ),
    setting!(
        "host-reply-wait",
        Some("TETHER_HUB_HOST_REPLY_WAIT"),
        "30s",
        Live,
        "How long a request passed on to a Mac's page may take before the hub answers that the Mac did not, 5s to 2m. Device operations keep their own longer limits.",
        |text, label| span(text, label, HOST_REPLY_WAIT.0, HOST_REPLY_WAIT.1).map(|_| ()),
        form(Form::Span(HOST_REPLY_WAIT.0, HOST_REPLY_WAIT.1))
    ),
    setting!(
        "queue-wait",
        Some("TETHER_HUB_QUEUE_WAIT"),
        "off",
        Live,
        "How long a booking or connection that names no wait waits for a busy device, 1s to 1h, or off.",
        |text, label| queue_wait(text, label).map(|_| ()),
        form(Form::Span(QUEUE_WAIT.0, QUEUE_WAIT.1)),
        words(&["off"])
    ),
    setting!(
        "queue-wait-max",
        Some("TETHER_HUB_QUEUE_WAIT_MAX"),
        "5m",
        Live,
        "The longest wait a caller may ask for, 1s to 1h.",
        |text, label| span(text, label, QUEUE_WAIT_MAX.0, QUEUE_WAIT_MAX.1).map(|_| ()),
        form(Form::Span(QUEUE_WAIT_MAX.0, QUEUE_WAIT_MAX.1))
    ),
    setting!(
        "routing",
        Some("TETHER_HUB_ROUTING"),
        "list",
        Live,
        "Which of several devices a request gets when it does not say: list (the order given) or warm (a started one first).",
        |text, label| routing(text, label).map(|_| ()),
        form(Form::Choice),
        words(&["list", "warm"])
    ),
    setting!(
        "load-history",
        Some("TETHER_HUB_LOAD_HISTORY"),
        "30",
        Live,
        "Days of each Mac's load samples to keep, 1 to 365.",
        |text, label| count(text, label, LOAD_HISTORY.0, LOAD_HISTORY.1, false).map(|_| ()),
        number,
        form(Form::Count(LOAD_HISTORY.0, LOAD_HISTORY.1))
    ),
    setting!(
        "host-retention",
        Some("TETHER_HUB_HOST_RETENTION"),
        "off",
        Live,
        "Days after which a Mac nobody saw leaves the list and has to join again, 1d to 400d, or off.",
        |text, label| host_retention(text, label).map(|_| ()),
        form(Form::Days(HOST_RETENTION.0, HOST_RETENTION.1)),
        words(&["off"])
    ),
    setting!(
        "build-unpacked-max",
        Some("TETHER_HUB_BUILD_UNPACKED_MAX"),
        "the build size limit",
        Live,
        "What an uploaded archive may unpack to, 1MiB to 20GiB.",
        |text, label| size(text, label, BUILD_UNPACKED_MAX.0, BUILD_UNPACKED_MAX.1).map(|_| ()),
        form(Form::Size(BUILD_UNPACKED_MAX.0, BUILD_UNPACKED_MAX.1))
    ),
    setting!(
        "min-free-disk",
        Some("TETHER_HUB_MIN_FREE_DISK"),
        "64MiB",
        Live,
        "What an upload must leave free on the hub's disk, 0 to 1TiB.",
        |text, label| size(text, label, MIN_FREE_DISK.0, MIN_FREE_DISK.1).map(|_| ()),
        form(Form::Size(MIN_FREE_DISK.0, MIN_FREE_DISK.1))
    ),
];

pub fn find(key: &str) -> Option<&'static Setting> {
    SETTINGS.find(key)
}

/// The setting `key`, or the sentence that says which ones there are.
pub fn known(key: &str) -> Result<&'static Setting, String> {
    SETTINGS.known(key)
}

pub fn option(setting: &Setting) -> String {
    setting.option()
}

// MARK: Ranges

/// What each limit accepts, in one place: the table's checks and [`Limits::from_values`] both read
/// these, so a setting cannot have two ranges. Seconds, or a count.
pub const LEASE_DEFAULT: (u64, u64) = (30, 12 * 3600);
pub const LEASE_MAX: (u64, u64) = (60, 12 * 3600);
pub const LEASE_IDLE: (u64, u64) = (30, 3600);
pub const QUEUE_PER_MAC: (u64, u64) = (1, 256);
pub const QUEUE_PER_ACCOUNT: (u64, u64) = (1, 64);
pub const DEVICES_PER_ACCOUNT: (u64, u64) = (1, 256);
/// An hour at least: the records also back the quotas and the closing of runs (see `booking`).
pub const BOOKING_RECORDS: (u64, u64) = (3600, 24 * 3600);
pub const BOOKING_RECORDS_MAX: (u64, u64) = (1000, 100_000);
pub const INSPECTION_RELEASE_WAIT: (u64, u64) = (1, 60);
pub const REMOVED_DEVICES: (u64, u64) = (60, 24 * 3600);
pub const ADMISSION_TIMEOUT: (u64, u64) = (1, 60);
/// MiB, from 64 MiB to the 2 GiB the hub takes of an upload unless told otherwise.
pub const RECORDING_LIMIT: (u64, u64) = (64, 2048);
pub const HOST_REPLY_WAIT: (u64, u64) = (5, 120);
pub const QUEUE_WAIT: (u64, u64) = (1, tether_hub_link::dial::LONGEST_WAIT_SECONDS);
pub const QUEUE_WAIT_MAX: (u64, u64) = QUEUE_WAIT;
/// Days.
pub const LOAD_HISTORY: (u64, u64) = (1, 365);
/// Days.
pub const HOST_RETENTION: (u64, u64) = (1, 400);
/// Bytes.
pub const BUILD_UNPACKED_MAX: (u64, u64) = (MIB, 20 * GIB);
/// Bytes.
pub const MIN_FREE_DISK: (u64, u64) = (0, TIB);

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
const TIB: u64 = 1024 * GIB;

// MARK: Reading values

/// `text` as seconds: a number of seconds, or a number with `s`, `m` or `h`, from `min` to `max`.
fn span(text: &str, label: &str, min: u64, max: u64) -> Result<u64, String> {
    let (digits, unit) = match text.char_indices().last() {
        Some((index, 's')) => (&text[..index], 1),
        Some((index, 'm')) => (&text[..index], 60),
        Some((index, 'h')) => (&text[..index], 3600),
        _ => (text, 1),
    };
    let seconds = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse::<u64>().ok())
        .flatten()
        .and_then(|number| number.checked_mul(unit));
    match seconds {
        Some(seconds) if (min..=max).contains(&seconds) => Ok(seconds),
        _ => Err(format!(
            "{label} expects a duration from {} to {}, such as 90s or 5m",
            span_text(min),
            span_text(max)
        )),
    }
}

/// `seconds` the shortest way: `1h`, `90s`.
pub fn span_text(seconds: u64) -> String {
    if seconds != 0 && seconds.is_multiple_of(3600) {
        format!("{}h", seconds / 3600)
    } else if seconds != 0 && seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

/// `text` as bytes: a whole number of them, or a number with `KiB`, `MiB`, `GiB` or `TiB`,
/// from `min` to `max`.
fn size(text: &str, label: &str, min: u64, max: u64) -> Result<u64, String> {
    let (digits, unit) = [("KiB", 1024), ("MiB", MIB), ("GiB", GIB), ("TiB", TIB)]
        .into_iter()
        .find_map(|(suffix, unit)| Some((text.strip_suffix(suffix)?, unit)))
        .unwrap_or((text, 1));
    let bytes = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse::<u64>().ok())
        .flatten()
        .and_then(|number| number.checked_mul(unit));
    match bytes {
        Some(bytes) if (min..=max).contains(&bytes) => Ok(bytes),
        _ => Err(format!(
            "{label} expects a size from {} to {}, such as 500MiB or 2GiB",
            size_text(min),
            size_text(max)
        )),
    }
}

/// `bytes` in the largest unit that divides them: `1GiB`, `64MiB`, `0`.
pub fn size_text(bytes: u64) -> String {
    [("TiB", TIB), ("GiB", GIB), ("MiB", MIB), ("KiB", 1024)]
        .into_iter()
        .find(|(_, unit)| bytes != 0 && bytes.is_multiple_of(*unit))
        .map_or_else(
            || bytes.to_string(),
            |(suffix, unit)| format!("{}{suffix}", bytes / unit),
        )
}

/// The wait a caller that names none gets, or nothing for `off`.
fn queue_wait(text: &str, label: &str) -> Result<Option<u64>, String> {
    if text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    span(text, label, QUEUE_WAIT.0, QUEUE_WAIT.1)
        .map(Some)
        .map_err(|error| format!("{error}, or off"))
}

/// How long a removed device stays listed, or nothing for `off`.
fn removed_devices(text: &str, label: &str) -> Result<Option<u64>, String> {
    if text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    span(text, label, REMOVED_DEVICES.0, REMOVED_DEVICES.1)
        .map(Some)
        .map_err(|error| format!("{error}, or off"))
}

/// After how many days away a Mac leaves the list, or nothing for `off`.
fn host_retention(text: &str, label: &str) -> Result<Option<u64>, String> {
    if text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    let days = (text.strip_suffix('d'))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u64>().ok())
        .filter(|days| (HOST_RETENTION.0..=HOST_RETENTION.1).contains(days));
    days.map(Some).ok_or_else(|| {
        format!(
            "{label} expects a number of days from {}d to {}d, such as 30d, or off",
            HOST_RETENTION.0, HOST_RETENTION.1
        )
    })
}

/// Whether `text` asks for started devices first.
fn routing(text: &str, label: &str) -> Result<bool, String> {
    match text.to_ascii_lowercase().as_str() {
        "list" => Ok(false),
        "warm" => Ok(true),
        _ => Err(format!("{label} expects list or warm")),
    }
}

fn component_installs(text: &str, label: &str) -> Result<Policy, String> {
    Policy::parse(text).ok_or_else(|| format!("{label} expects off, administrators or bookings"))
}

/// `text` as a count from `min` to `max`; with `off`, that word is `None`.
fn count(text: &str, label: &str, min: u64, max: u64, off: bool) -> Result<Option<u64>, String> {
    if off && text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    match text.parse::<u64>() {
        Ok(number) if text.bytes().all(|b| b.is_ascii_digit()) && (min..=max).contains(&number) => {
            Ok(Some(number))
        }
        _ => Err(format!(
            "{label} expects a number from {min} to {max}{}",
            if off { ", or off" } else { "" }
        )),
    }
}

/// `on` or `off`.
fn switch(text: &str, label: &str) -> Result<bool, String> {
    match text.to_ascii_lowercase().as_str() {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("{label} expects on or off")),
    }
}

/// The program `text` names, or nothing for `off`.
fn admission_command(text: &str, label: &str) -> Result<Option<Program>, String> {
    if text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    Program::parse(text, label).map(Some)
}

/// The program that decides on new claims, when `value` gives one that may run: only root and the
/// hub's user can change it. `current` is the one in force, which each run checks anyway.
pub fn admission_program(
    value: Option<(String, String)>,
    current: Option<&Arc<Program>>,
) -> Result<Option<Arc<Program>>, String> {
    let Some((text, label)) = value else {
        return Ok(None);
    };
    let Some(program) = admission_command(&text, &label)? else {
        return Ok(None);
    };
    if let Some(current) = current.filter(|current| ***current == program) {
        return Ok(Some(Arc::clone(current)));
    }
    program.trusted().map_err(|error| error.sentence(&label))?;
    Ok(Some(Arc::new(program)))
}

/// The exact proxy addresses `text` lists.
pub fn trusted_proxies(
    text: &str,
    label: &str,
) -> Result<std::collections::HashSet<std::net::IpAddr>, String> {
    text.split(',')
        .map(|entry| {
            entry.trim().parse::<std::net::IpAddr>().map_err(|_| {
                format!(
                    "Give {label} as a comma-separated list of exact IP addresses, without ports or network prefixes."
                )
            })
        })
        .collect()
}

/// The settings that differ from their default and are not paths, by key, each as the text its
/// option takes: what `status` shows. `value` gives each setting's text, if it has one. The
/// limits are judged together, since a default length that is fine beside one maximum is not
/// beside another.
pub fn shown(value: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut shown = BTreeMap::new();
    let limits = Limits::from_values(|key| value(key).map(|text| (text, key.to_owned())));
    match limits {
        Ok(limits) => shown.extend(limits.shown()),
        // A combination the hub refuses: show what the file says, key by key.
        Err(_) => {
            for setting in TABLE.iter().filter(|s| !s.path && s.apply == Apply::Live) {
                if let Some(text) = value(setting.key) {
                    shown.insert(setting.key.to_owned(), text);
                }
            }
        }
    }
    for setting in TABLE
        .iter()
        .filter(|s| !s.path && s.apply == Apply::Restart)
    {
        if let Some(text) = value(setting.key)
            && text != setting.default
        {
            shown.insert(setting.key.to_owned(), text);
        }
    }
    shown
}

// MARK: Limits

/// The limits of a booking, its queue and a recording: the settings a running hub applies when the file
/// changes. Lowering one never ends a hold that runs; it counts from the next grant or renewal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The length of a booking when the client sends none, in seconds.
    pub lease_default: Option<u64>,
    /// The longest a booking may last, in seconds.
    pub lease_max: u64,
    /// How long an agent's hold may sit without a request, in seconds.
    pub lease_idle: u64,
    pub queue_per_mac: usize,
    pub queue_per_account: usize,
    /// Devices one account holds at once over all Macs; `None` is no limit.
    pub devices_per_account: Option<usize>,
    pub ios_devices_per_account: Option<usize>,
    pub android_devices_per_account: Option<usize>,
    /// How long an ended booking is remembered, in seconds.
    pub booking_records: u64,
    /// The ended bookings remembered at once, and the booking records of one hour beside which a
    /// run can still be closed.
    pub booking_records_max: usize,
    /// How long the hub waits for a Mac to say it has let an inspected device go, in seconds.
    pub inspection_release_wait: u64,
    /// How long a device that left stays listed as recently removed, in seconds; `None` lists
    /// none.
    pub removed_devices: Option<u64>,
    /// Whether the hub passes on requests to install iOS runtimes and Android images, and which.
    pub component_installs: Policy,
    pub component_ios: Allowed,
    pub component_android: Allowed,
    /// How long the admission program may take, in seconds.
    pub admission_timeout: u64,
    /// Whether agents get devices only on Macs that serve agents alone.
    pub agents_only_macs: bool,
    /// Whether administrator tokens work and can be made.
    pub admin_tokens: bool,
    /// Whether a member can sign in a command line on the fleet page.
    pub cli_logins: bool,
    /// Whether an administrator signed in on the fleet page can change what the hub's own computer
    /// can.
    pub web_administration: bool,
    /// The size at which the page saves a browser recording, in MiB.
    pub recording_limit: u64,
    /// How long a request passed on to a Mac's page may take, in seconds.
    pub host_reply_wait: u64,
    /// The wait of a booking or connection that names none, in seconds; `None` is none.
    pub queue_wait: Option<u64>,
    /// The longest wait a caller may ask for, in seconds.
    pub queue_wait_max: u64,
    /// Whether a request that may take one of several devices, and does not say which way, gets
    /// a started one first.
    pub warm_routing: bool,
    /// How long load samples are kept, in days.
    pub load_history: u64,
    /// After how many days away a Mac leaves the list; `None` keeps every Mac.
    pub host_retention: Option<u64>,
    /// What an uploaded archive may unpack to, in bytes; `None` is the build size limit.
    pub build_unpacked_max: Option<u64>,
    /// What an upload must leave free on the hub's disk, in bytes.
    pub min_free_disk: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            lease_default: None,
            lease_max: 3600,
            lease_idle: 300,
            queue_per_mac: 32,
            queue_per_account: 4,
            devices_per_account: None,
            ios_devices_per_account: None,
            android_devices_per_account: None,
            booking_records: 3600,
            booking_records_max: 16_384,
            inspection_release_wait: 10,
            removed_devices: Some(3600),
            component_installs: Policy::Off,
            component_ios: Allowed::Any,
            component_android: Allowed::Any,
            admission_timeout: 5,
            agents_only_macs: false,
            admin_tokens: false,
            cli_logins: true,
            web_administration: true,
            recording_limit: 512,
            host_reply_wait: 30,
            queue_wait: None,
            queue_wait_max: 300,
            warm_routing: false,
            load_history: 30,
            host_retention: None,
            build_unpacked_max: None,
            min_free_disk: 64 * MIB,
        }
    }
}

impl Limits {
    /// The limits when `value` gives the text of each setting that has one. A value that does
    /// not parse, or a default longer than the maximum, is refused with a sentence.
    pub fn from_values(value: impl Fn(&str) -> Option<(String, String)>) -> Result<Self, String> {
        let mut limits = Self::default();
        let seconds = |key: &str, (min, max): (u64, u64)| {
            value(key)
                .map(|(text, label)| span(&text, &label, min, max))
                .transpose()
        };
        let number = |key: &str, (min, max): (u64, u64), off: bool| {
            value(key)
                .map(|(text, label)| count(&text, &label, min, max, off))
                .transpose()
        };
        limits.lease_default = seconds("lease-default", LEASE_DEFAULT)?;
        if let Some(max) = seconds("lease-max", LEASE_MAX)? {
            limits.lease_max = max;
        }
        if let Some(idle) = seconds("lease-idle", LEASE_IDLE)? {
            limits.lease_idle = idle;
        }
        if let Some(Some(each)) = number("queue-per-mac", QUEUE_PER_MAC, false)? {
            limits.queue_per_mac = each as usize;
        }
        if let Some(Some(each)) = number("queue-per-account", QUEUE_PER_ACCOUNT, false)? {
            limits.queue_per_account = each as usize;
        }
        let devices = |key| {
            number(key, DEVICES_PER_ACCOUNT, true)
                .map(|limit| limit.flatten().map(|each| each as usize))
        };
        limits.devices_per_account = devices("devices-per-account")?;
        limits.ios_devices_per_account = devices("ios-devices-per-account")?;
        limits.android_devices_per_account = devices("android-devices-per-account")?;
        if let Some(kept) = seconds("booking-records", BOOKING_RECORDS)? {
            limits.booking_records = kept;
        }
        if let Some(Some(most)) = number("booking-records-max", BOOKING_RECORDS_MAX, false)? {
            limits.booking_records_max = most as usize;
        }
        if let Some(wait) = seconds("inspection-release-wait", INSPECTION_RELEASE_WAIT)? {
            limits.inspection_release_wait = wait;
        }
        if let Some((text, label)) = value("removed-devices") {
            limits.removed_devices = removed_devices(&text, &label)?;
        }
        if let Some((text, label)) = value("component-installs") {
            limits.component_installs = component_installs(&text, &label)?;
        }
        if let Some((text, label)) = value("component-ios") {
            limits.component_ios = Allowed::parse(Platform::Ios, &text, &label)?;
        }
        if let Some((text, label)) = value("component-android") {
            limits.component_android = Allowed::parse(Platform::Android, &text, &label)?;
        }
        if let Some(limit) = seconds("admission-timeout", ADMISSION_TIMEOUT)? {
            limits.admission_timeout = limit;
        }
        if let Some((text, label)) = value("agents-only-macs") {
            limits.agents_only_macs = switch(&text, &label)?;
        }
        if let Some((text, label)) = value("admin-tokens") {
            limits.admin_tokens = switch(&text, &label)?;
        }
        if let Some((text, label)) = value("cli-logins") {
            limits.cli_logins = switch(&text, &label)?;
        }
        if let Some((text, label)) = value("web-administration") {
            limits.web_administration = switch(&text, &label)?;
        }
        if let Some(Some(mib)) = number("recording-limit", RECORDING_LIMIT, false)? {
            limits.recording_limit = mib;
        }
        if let Some(wait) = seconds("host-reply-wait", HOST_REPLY_WAIT)? {
            limits.host_reply_wait = wait;
        }
        if let Some((text, label)) = value("queue-wait") {
            limits.queue_wait = queue_wait(&text, &label)?;
        }
        if let Some(max) = seconds("queue-wait-max", QUEUE_WAIT_MAX)? {
            limits.queue_wait_max = max;
        }
        if let Some((text, label)) = value("routing") {
            limits.warm_routing = routing(&text, &label)?;
        }
        if let Some(Some(days)) = number("load-history", LOAD_HISTORY, false)? {
            limits.load_history = days;
        }
        if let Some((text, label)) = value("host-retention") {
            limits.host_retention = host_retention(&text, &label)?;
        }
        let bytes = |key: &str, (min, max): (u64, u64)| {
            value(key)
                .map(|(text, label)| size(&text, &label, min, max))
                .transpose()
        };
        limits.build_unpacked_max = bytes("build-unpacked-max", BUILD_UNPACKED_MAX)?;
        if let Some(free) = bytes("min-free-disk", MIN_FREE_DISK)? {
            limits.min_free_disk = free;
        }
        if let Some(default) = limits.lease_default
            && default > limits.lease_max
        {
            // Name where each value came from: an option may be what stands in the way.
            let name = |key: &str| value(key).map_or_else(|| key.to_owned(), |(_, label)| label);
            return Err(format!(
                "{} ({}) is longer than {} ({}). Lower the default or raise the maximum.",
                name("lease-default"),
                span_text(default),
                name("lease-max"),
                span_text(limits.lease_max)
            ));
        }
        if let Some(wait) = limits.queue_wait
            && wait > limits.queue_wait_max
        {
            let name = |key: &str| value(key).map_or_else(|| key.to_owned(), |(_, label)| label);
            return Err(format!(
                "{} ({}) is longer than {} ({}). Lower the wait or raise the maximum.",
                name("queue-wait"),
                span_text(wait),
                name("queue-wait-max"),
                span_text(limits.queue_wait_max)
            ));
        }
        Ok(limits)
    }
}

impl Limits {
    /// The limits that differ from their default, by key, each as the text its option takes.
    pub fn shown(&self) -> BTreeMap<String, String> {
        let default = Self::default();
        let mut shown = BTreeMap::new();
        let mut add = |key: &str, different: bool, text: String| {
            if different {
                shown.insert(key.to_owned(), text);
            }
        };
        add(
            "lease-default",
            self.lease_default != default.lease_default,
            self.lease_default.map(span_text).unwrap_or_default(),
        );
        add(
            "lease-max",
            self.lease_max != default.lease_max,
            span_text(self.lease_max),
        );
        add(
            "lease-idle",
            self.lease_idle != default.lease_idle,
            span_text(self.lease_idle),
        );
        add(
            "queue-per-mac",
            self.queue_per_mac != default.queue_per_mac,
            self.queue_per_mac.to_string(),
        );
        add(
            "queue-per-account",
            self.queue_per_account != default.queue_per_account,
            self.queue_per_account.to_string(),
        );
        for (key, limit) in [
            ("devices-per-account", self.devices_per_account),
            ("ios-devices-per-account", self.ios_devices_per_account),
            (
                "android-devices-per-account",
                self.android_devices_per_account,
            ),
        ] {
            if let Some(limit) = limit {
                add(key, true, limit.to_string());
            }
        }
        add(
            "booking-records",
            self.booking_records != default.booking_records,
            span_text(self.booking_records),
        );
        add(
            "booking-records-max",
            self.booking_records_max != default.booking_records_max,
            self.booking_records_max.to_string(),
        );
        add(
            "inspection-release-wait",
            self.inspection_release_wait != default.inspection_release_wait,
            span_text(self.inspection_release_wait),
        );
        add(
            "removed-devices",
            self.removed_devices != default.removed_devices,
            self.removed_devices.map_or("off".into(), span_text),
        );
        add(
            "component-installs",
            self.component_installs != default.component_installs,
            self.component_installs.as_str().to_owned(),
        );
        add(
            "component-ios",
            self.component_ios != default.component_ios,
            self.component_ios.to_string(),
        );
        add(
            "component-android",
            self.component_android != default.component_android,
            self.component_android.to_string(),
        );
        add(
            "admission-timeout",
            self.admission_timeout != default.admission_timeout,
            span_text(self.admission_timeout),
        );
        add(
            "agents-only-macs",
            self.agents_only_macs != default.agents_only_macs,
            if self.agents_only_macs { "on" } else { "off" }.to_owned(),
        );
        add(
            "admin-tokens",
            self.admin_tokens != default.admin_tokens,
            if self.admin_tokens { "on" } else { "off" }.to_owned(),
        );
        add(
            "cli-logins",
            self.cli_logins != default.cli_logins,
            if self.cli_logins { "on" } else { "off" }.to_owned(),
        );
        add(
            "web-administration",
            self.web_administration != default.web_administration,
            if self.web_administration { "on" } else { "off" }.to_owned(),
        );
        add(
            "recording-limit",
            self.recording_limit != default.recording_limit,
            self.recording_limit.to_string(),
        );
        add(
            "host-reply-wait",
            self.host_reply_wait != default.host_reply_wait,
            span_text(self.host_reply_wait),
        );
        add(
            "queue-wait",
            self.queue_wait != default.queue_wait,
            self.queue_wait.map(span_text).unwrap_or_default(),
        );
        add(
            "queue-wait-max",
            self.queue_wait_max != default.queue_wait_max,
            span_text(self.queue_wait_max),
        );
        add(
            "routing",
            self.warm_routing != default.warm_routing,
            if self.warm_routing { "warm" } else { "list" }.to_owned(),
        );
        add(
            "load-history",
            self.load_history != default.load_history,
            self.load_history.to_string(),
        );
        add(
            "host-retention",
            self.host_retention != default.host_retention,
            (self.host_retention).map_or("off".into(), |days| format!("{days}d")),
        );
        add(
            "build-unpacked-max",
            self.build_unpacked_max != default.build_unpacked_max,
            self.build_unpacked_max.map(size_text).unwrap_or_default(),
        );
        add(
            "min-free-disk",
            self.min_free_disk != default.min_free_disk,
            size_text(self.min_free_disk),
        );
        shown
    }
}

/// The settings of the file that differ from their default, by key, for `status` when no hub
/// runs. Paths are left out.
pub fn shown_in_file(folder: &Path) -> Result<BTreeMap<String, String>, String> {
    let file = read(folder)?;
    Ok(shown(|key| file.get(key).cloned()))
}

// MARK: Following the file

/// The limits a running hub applies, and what it needs to follow `settings.json`: a limit that an
/// option or a variable gave stays as started, the others follow the file.
#[derive(Debug)]
pub struct Live {
    limits: Limits,
    program: Option<Arc<Program>>,
    pinned: BTreeMap<&'static str, String>,
    variables: BTreeSet<&'static str>,
    /// What `status` shows of the settings that need a restart, from start.
    restart: BTreeMap<String, String>,
    /// What the file held of them at start, and what it holds now of the others.
    file: BTreeMap<&'static str, String>,
    /// The settings whose value in the file waits for a restart, by key.
    waiting: Vec<String>,
    seen: Option<Fingerprint>,
    /// Why the file is refused, while it is.
    failing: Option<String>,
}

/// What a check of the file found.
#[derive(Debug, PartialEq, Eq)]
pub enum Followed {
    /// The file did not change.
    Same,
    /// The file changed. `limits` are the keys of the limits now different, and `restart` those of
    /// the settings that need a restart whose value in the file differs from the one the hub runs
    /// with. Both can be empty: a change that moves nothing.
    Applied {
        limits: Vec<String>,
        restart: Vec<String>,
    },
    /// The file changed and is refused; the limits in force stay. Told once for each reason, so
    /// that who repairs one fault hears of the next.
    Refused(String),
    /// The file is still refused and was told about already.
    StillRefused,
}

impl Default for Live {
    fn default() -> Self {
        Self::new(Applied::default())
    }
}

impl Live {
    pub fn new(applied: Applied) -> Self {
        let restart = applied
            .shown
            .into_iter()
            .filter(|(key, _)| find(key).is_some_and(|setting| setting.apply == Apply::Restart))
            .collect();
        Self {
            limits: applied.limits,
            program: applied.program,
            pinned: applied.pinned,
            variables: applied.variables,
            restart,
            file: applied.file,
            waiting: Vec::new(),
            seen: applied.seen,
            failing: None,
        }
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The program that decides on new claims, if there is one.
    pub fn admission_program(&self) -> Option<Arc<Program>> {
        self.program.clone()
    }

    /// Replaces the limits and what the file looked like when they were read.
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    /// Whether the file was refused when last looked at.
    pub fn failing(&self) -> bool {
        self.failing.is_some()
    }

    /// The settings that differ from their default, for `status`.
    pub fn shown(&self) -> BTreeMap<String, String> {
        let mut shown = self.restart.clone();
        shown.extend(self.limits.shown());
        shown
    }

    /// Remembers the file as it is when the hub did not say what it looked like before it read
    /// it, so the next check only reacts to a later change.
    pub fn mark(&mut self, folder: &Path) {
        if self.seen.is_none() {
            self.seen = Some(fingerprint(folder));
        }
    }

    /// Reads the file again if it changed and applies the limits it holds. A file that is
    /// refused leaves the limits in force and is reported once for each reason.
    pub fn follow(&mut self, folder: &Path) -> Followed {
        let now = fingerprint(folder);
        if self.seen == Some(now) {
            return Followed::Same;
        }
        let read = read(folder).and_then(|file| {
            let value = |key: &str| match self.pinned.get(key) {
                Some(text) => Some((text.clone(), option_label(key))),
                None => file.get(key).map(|text| (text.clone(), file_label(key))),
            };
            let limits = Limits::from_values(value)?;
            let command = value("admission-command");
            Ok((limits, command, file))
        });
        self.seen = Some(now);
        let result = read.and_then(|(limits, command, file)| {
            let program = admission_program(command, self.program.as_ref()).inspect_err(|_| {
                // The program can be put right without a change of the settings file, so the file
                // is read again at the next look.
                self.seen = None;
            })?;
            Ok((limits, program, file))
        });
        match result {
            Ok((limits, program, file)) => {
                let (before, after) = (self.limits.shown(), limits.shown());
                let mut changed: Vec<String> = before
                    .keys()
                    .chain(after.keys())
                    .filter(|key| before.get(*key) != after.get(*key))
                    .cloned()
                    .collect();
                if self.program != program {
                    changed.push("admission-command".to_owned());
                }
                changed.sort();
                changed.dedup();
                // A setting that needs a restart waits when the file says something other than
                // it did at start. One that an option or a variable gave would not change.
                let restart: Vec<String> = TABLE
                    .iter()
                    .filter(|setting| setting.apply == Apply::Restart && setting.file)
                    .filter(|setting| !self.pinned.contains_key(setting.key))
                    .filter(|setting| {
                        let text = |value: Option<&String>| {
                            value.map_or(setting.default, String::as_str).to_owned()
                        };
                        text(file.get(setting.key)) != text(self.file.get(setting.key))
                    })
                    .map(|setting| setting.key.to_owned())
                    .collect();
                for setting in TABLE.iter().filter(|s| s.apply == Apply::Live) {
                    match file.get(setting.key) {
                        Some(text) => self.file.insert(setting.key, text.clone()),
                        None => self.file.remove(setting.key),
                    };
                }
                self.limits = limits;
                self.program = program;
                self.waiting.clone_from(&restart);
                self.failing = None;
                Followed::Applied {
                    limits: changed,
                    restart,
                }
            }
            Err(message) if self.failing.as_ref() != Some(&message) => {
                self.failing = Some(message.clone());
                Followed::Refused(message)
            }
            Err(_) => Followed::StillRefused,
        }
    }
}

// MARK: The file

/// The values `settings.json` holds; see [`SettingsFile::read`].
pub fn read(folder: &Path) -> Result<BTreeMap<String, String>, String> {
    SETTINGS.read(folder)
}

/// The entries of the file for `keys` only; see [`SettingsFile::read_keys`].
pub fn read_keys(folder: &Path, keys: &[&str]) -> Result<BTreeMap<String, String>, String> {
    SETTINGS.read_keys(folder, keys)
}

fn file_label(key: &str) -> String {
    SETTINGS.label(key)
}

/// Whether the state folder belongs to the user running this command.
pub fn own_folder(folder: &Path) -> Result<(), String> {
    SETTINGS.own_folder(folder)
}

/// Changes the file under the state folder's lock, so two commands run at once do not lose each
/// other's change, and writes it atomically (0600). Nothing is written when `change` or the
/// check of the whole result fails. Returns the values the file now holds.
pub fn update(
    state: &StateDir,
    change: impl FnOnce(&mut BTreeMap<String, String>) -> Result<(), String>,
) -> Result<BTreeMap<String, String>, String> {
    own_folder(state.path())?;
    let lock = state.lock().map_err(|error| error.to_string())?;
    update_locked(state, &lock, change, write_json)
}

/// [`update`] for whoever holds the folder's lock already, to look at the file and change it as
/// one step. `write` puts the checked result into the file, or not, to learn only whether it
/// would do.
pub(crate) fn update_locked(
    state: &StateDir,
    _lock: &Lock,
    change: impl FnOnce(&mut BTreeMap<String, String>) -> Result<(), String>,
    write: impl FnOnce(&Path, &serde_json::Value) -> std::io::Result<()>,
) -> Result<BTreeMap<String, String>, String> {
    SETTINGS.update_locked(state.path(), change, write)
}

/// `message` about a file of the state folder, with the file's name and not where the folder is:
/// for an answer that leaves the hub's computer.
pub(crate) fn without_folder(folder: &Path, message: &str) -> String {
    let folder = folder.display().to_string();
    let within = format!("{}/", folder.trim_end_matches('/'));
    message
        .replace(&within, "")
        .replace(&folder, "the state folder")
}

fn option_label(key: &str) -> String {
    format!("--{key}")
}

/// Where the file is.
pub fn path(folder: &Path) -> PathBuf {
    SETTINGS.path(folder)
}

/// What the file looks like now, to tell later whether it changed.
pub fn fingerprint(folder: &Path) -> Fingerprint {
    SETTINGS.fingerprint(folder)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use serde_json::{Value, json};

    use super::*;

    fn folder(name: &str) -> (PathBuf, StateDir) {
        let path = std::env::temp_dir().join(format!(
            "tether-hub-settings-{name}-{}-{}",
            std::process::id(),
            &crate::secrets::random_secret()[..8]
        ));
        let _ = std::fs::remove_dir_all(&path);
        let state = StateDir::open(&path).unwrap();
        (path, state)
    }

    #[test]
    fn every_option_and_variable_is_named_after_its_key() {
        let mut seen = std::collections::HashSet::new();
        for setting in TABLE {
            assert!(seen.insert(setting.key), "{} twice", setting.key);
            if setting.key == "admission-command" {
                // Only the file and the command line may name a program.
                assert_eq!(setting.variable, None);
                continue;
            }
            assert_eq!(
                setting.variable,
                Some(
                    format!(
                        "TETHER_HUB_{}",
                        setting.key.to_uppercase().replace('-', "_")
                    )
                    .as_str()
                )
            );
            assert!(!setting.help.is_empty());
        }
    }

    #[test]
    fn the_defaults_are_the_limits_the_hub_always_had() {
        assert_eq!(Limits::from_values(|_| None).unwrap(), Limits::default());
        let limits = Limits::default();
        assert_eq!(
            (
                limits.lease_max,
                limits.lease_idle,
                limits.queue_per_mac,
                limits.queue_per_account,
                limits.booking_records
            ),
            (3600, 300, 32, 4, 3600)
        );
    }

    #[test]
    fn each_limit_refuses_what_is_out_of_range_in_the_words_of_its_option() {
        for (key, value, wants) in [
            ("lease-default", "29s", "30s to 12h"),
            ("lease-max", "59s", "1m to 12h"),
            ("lease-max", "13h", "1m to 12h"),
            ("lease-idle", "29", "30s to 1h"),
            ("lease-idle", "2h", "30s to 1h"),
            ("queue-per-mac", "0", "1 to 256"),
            ("queue-per-mac", "257", "1 to 256"),
            ("queue-per-account", "65", "1 to 64"),
            ("queue-per-account", "off", "1 to 64"),
            ("devices-per-account", "0", "1 to 256, or off"),
            ("devices-per-account", "many", "1 to 256, or off"),
            ("ios-devices-per-account", "0", "1 to 256, or off"),
            ("android-devices-per-account", "257", "1 to 256, or off"),
            ("booking-records", "59m", "1h to 24h"),
            ("booking-records", "25h", "1h to 24h"),
            ("booking-records-max", "999", "1000 to 100000"),
            ("booking-records-max", "100001", "1000 to 100000"),
            ("booking-records-max", "off", "1000 to 100000"),
            ("inspection-release-wait", "0", "1s to 1m"),
            ("inspection-release-wait", "61s", "1s to 1m"),
            (
                "removed-devices",
                "59s",
                "1m to 24h, such as 90s or 5m, or off",
            ),
            ("removed-devices", "25h", "1m to 24h"),
            (
                "component-installs",
                "on",
                "off, administrators or bookings",
            ),
            ("component-ios", "18;x", "any, none or a list"),
            ("component-android", "35:other", "any, none or a list"),
            ("admission-timeout", "0", "1s to 1m"),
            ("admission-timeout", "61s", "1s to 1m"),
            ("agents-only-macs", "yes", "on or off"),
            ("admin-tokens", "1", "on or off"),
            ("cli-logins", "no", "on or off"),
            ("web-administration", "0", "on or off"),
            ("admission-command", "admit", "absolute path"),
            ("admission-command", "", "absolute path"),
            ("admission-command", "[]", "absolute path"),
            ("admission-command", "[\"/bin/x\", 1]", "absolute path"),
            ("recording-limit", "63", "64 to 2048"),
            ("recording-limit", "2049", "64 to 2048"),
            ("host-reply-wait", "4s", "5s to 2m"),
            ("host-reply-wait", "121", "5s to 2m"),
            ("queue-wait", "0", "1s to 1h, such as 90s or 5m, or off"),
            ("queue-wait", "61m", "1s to 1h"),
            ("queue-wait-max", "0", "1s to 1h"),
            ("queue-wait-max", "off", "1s to 1h"),
            ("queue-wait-max", "2h", "1s to 1h"),
            ("routing", "random", "list or warm"),
            ("load-history", "0", "1 to 365"),
            ("load-history", "366", "1 to 365"),
            ("load-history", "30d", "1 to 365"),
            ("host-retention", "0d", "1d to 400d, such as 30d, or off"),
            ("host-retention", "401d", "1d to 400d"),
            ("host-retention", "30", "1d to 400d"),
            ("host-retention", "720h", "1d to 400d"),
            ("host-retention", "+3d", "1d to 400d"),
            ("build-unpacked-max", "1023KiB", "1MiB to 20GiB"),
            ("build-unpacked-max", "21GiB", "1MiB to 20GiB"),
            ("build-unpacked-max", "1GB", "1MiB to 20GiB"),
            ("min-free-disk", "2TiB", "0 to 1TiB"),
            ("min-free-disk", "-1", "0 to 1TiB"),
        ] {
            let setting = find(key).unwrap();
            let error = (setting.check)(value, &option(setting)).unwrap_err();
            assert!(error.starts_with(&format!("--{key} expects")), "{error}");
            assert!(error.contains(wants), "{error}");
        }
        for (key, value) in [
            ("lease-default", "30s"),
            ("lease-max", "12h"),
            ("lease-idle", "1h"),
            ("queue-per-mac", "256"),
            ("queue-per-account", "1"),
            ("devices-per-account", "off"),
            ("devices-per-account", "256"),
            ("ios-devices-per-account", "off"),
            ("ios-devices-per-account", "1"),
            ("android-devices-per-account", "off"),
            ("android-devices-per-account", "256"),
            ("booking-records", "24h"),
            ("booking-records-max", "1000"),
            ("booking-records-max", "100000"),
            ("inspection-release-wait", "1s"),
            ("inspection-release-wait", "1m"),
            ("removed-devices", "off"),
            ("removed-devices", "1m"),
            ("removed-devices", "24h"),
            ("component-installs", "bookings"),
            ("component-ios", "18,26.0"),
            ("component-android", "none"),
            ("admission-timeout", "60"),
            ("agents-only-macs", "on"),
            ("admin-tokens", "on"),
            ("cli-logins", "off"),
            ("web-administration", "off"),
            ("admission-command", "off"),
            ("admission-command", "/opt/my rules/admit"),
            ("admission-command", "[\"/opt/admit\", \"--pool\", \"a b\"]"),
            ("recording-limit", "64"),
            ("recording-limit", "2048"),
            ("host-reply-wait", "5s"),
            ("host-reply-wait", "2m"),
            ("queue-wait", "off"),
            ("queue-wait", "1s"),
            ("queue-wait", "1h"),
            ("queue-wait-max", "1"),
            ("queue-wait-max", "1h"),
            ("routing", "list"),
            ("routing", "warm"),
            ("load-history", "1"),
            ("load-history", "365"),
            ("host-retention", "off"),
            ("host-retention", "1d"),
            ("host-retention", "400d"),
            ("build-unpacked-max", "1MiB"),
            ("build-unpacked-max", "20GiB"),
            ("min-free-disk", "0"),
            ("min-free-disk", "1TiB"),
            ("min-free-disk", "1048576"),
        ] {
            let setting = find(key).unwrap();
            (setting.check)(value, &option(setting)).unwrap();
        }
    }

    #[test]
    fn a_default_longer_than_the_maximum_is_refused() {
        let error = Limits::from_values(|key| match key {
            "lease-default" => Some(("2h".into(), "--lease-default".into())),
            "lease-max" => Some(("1h".into(), "--lease-max".into())),
            _ => None,
        })
        .unwrap_err();
        assert!(
            error.contains("--lease-default (2h) is longer than --lease-max (1h)"),
            "{error}"
        );
    }

    #[test]
    fn every_added_setting_defaults_to_what_the_hub_did_before_and_is_shown_as_typed() {
        let limits = Limits::default();
        assert_eq!(
            (
                limits.host_reply_wait,
                limits.queue_wait,
                limits.queue_wait_max,
                limits.warm_routing,
                limits.load_history,
                limits.host_retention,
                limits.build_unpacked_max,
                limits.min_free_disk
            ),
            (30, None, 300, false, 30, None, None, 64 * MIB)
        );
        let given = [
            ("host-reply-wait", "45s"),
            ("queue-wait", "2m"),
            ("queue-wait-max", "1h"),
            ("routing", "warm"),
            ("load-history", "90"),
            ("host-retention", "30d"),
            ("build-unpacked-max", "2GiB"),
            ("min-free-disk", "1GiB"),
        ];
        let set = Limits::from_values(|key| {
            given
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, text)| ((*text).to_owned(), key.to_owned()))
        })
        .unwrap();
        let shown = set.shown();
        for (key, text) in given {
            assert_eq!(shown[key], text);
        }
        assert_eq!(shown.len(), given.len());
        assert_eq!(size_text(1536), "1536");
        assert_eq!(size_text(2048), "2KiB");
    }

    #[test]
    fn a_wait_longer_than_the_maximum_is_refused() {
        let error = Limits::from_values(|key| match key {
            "queue-wait" => Some(("10m".into(), "--queue-wait".into())),
            _ => None,
        })
        .unwrap_err();
        assert!(
            error.contains("--queue-wait (10m) is longer than queue-wait-max (5m)"),
            "{error}"
        );
    }

    #[test]
    fn writes_privately_reads_back_and_keeps_numbers_numbers() {
        let (path, state) = folder("write");
        assert!(read(&path).unwrap().is_empty());
        update(&state, |values| {
            values.insert("lease-max".into(), "2h".into());
            values.insert("queue-per-mac".into(), "64".into());
            Ok(())
        })
        .unwrap();
        let file = path.join(FILE);
        assert_eq!(std::fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        let text = std::fs::read_to_string(&file).unwrap();
        let json: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["settings"]["lease-max"], "2h");
        assert_eq!(json["settings"]["queue-per-mac"], 64);
        assert_eq!(read(&path).unwrap()["queue-per-mac"], "64");
        // A refused change leaves the file as it was.
        let before = std::fs::read(&file).unwrap();
        assert!(
            update(&state, |values| {
                values.insert("lease-max".into(), "12h".into());
                values.insert("lease-default".into(), "13h".into());
                Ok(())
            })
            .is_err()
        );
        assert_eq!(std::fs::read(&file).unwrap(), before);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn refuses_a_file_that_cannot_be_trusted_and_names_it() {
        let (path, _state) = folder("refuse");
        let file = path.join(FILE);
        let write = |text: &str, mode: u32| {
            let _ = std::fs::remove_file(&file);
            std::fs::write(&file, text).unwrap();
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(mode))
                .unwrap();
        };
        for (text, wants) in [
            ("{", "is not valid"),
            ("[]", "must be a JSON object"),
            (r#"{"settings":{}}"#, "no version number"),
            (r#"{"version":2,"settings":{}}"#, "newer tether-hub"),
            (r#"{"version":1}"#, "\"settings\" object"),
            (
                r#"{"version":1,"settings":{},"extra":1}"#,
                "unknown entry “extra”",
            ),
            (
                r#"{"version":1,"settings":{"lease-maxx":"1h"}}"#,
                "no setting “lease-maxx”",
            ),
            (
                r#"{"version":1,"settings":{"state-dir":"/x"}}"#,
                "cannot be set in the file",
            ),
            (
                r#"{"version":1,"settings":{"lease-max":true}}"#,
                "text or a whole number",
            ),
            (
                r#"{"version":1,"settings":{"lease-max":-1}}"#,
                "text or a whole number",
            ),
            (
                r#"{"version":1,"settings":{"lease-max":"1d"}}"#,
                "lease-max in settings.json expects",
            ),
        ] {
            write(text, 0o600);
            let error = read(&path).unwrap_err();
            assert!(error.contains(wants), "{text}: {error}");
            assert!(error.contains(FILE), "{error}");
        }
        write(r#"{"version":1,"settings":{}}"#, 0o644);
        assert!(read(&path).unwrap_err().contains("chmod 600"));
        write(r#"{"version":1,"settings":{}}"#, 0o600);
        std::fs::remove_file(&file).unwrap();
        std::fs::write(path.join("elsewhere"), r#"{"version":1,"settings":{}}"#).unwrap();
        std::os::unix::fs::symlink(path.join("elsewhere"), &file).unwrap();
        assert!(read(&path).unwrap_err().contains("symbolic link"));
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn two_writers_at_once_keep_both_changes() {
        let (path, _state) = folder("writers");
        let writers: Vec<_> = [
            "lease-idle",
            "lease-max",
            "queue-per-mac",
            "queue-per-account",
            "booking-records",
            "lease-default",
        ]
        .into_iter()
        .zip(["1m", "2h", "10", "3", "90m", "5m"])
        .map(|(key, value)| {
            let path = path.clone();
            std::thread::spawn(move || {
                let state = StateDir::open(&path).unwrap();
                for _ in 0..5 {
                    update(&state, |values| {
                        values.insert(key.into(), value.into());
                        Ok(())
                    })
                    .unwrap();
                }
            })
        })
        .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        assert_eq!(read(&path).unwrap().len(), 6);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn the_limits_are_judged_together_for_what_status_shows() {
        // A default length that is fine alone is not beside a lower maximum: the pair is shown as
        // written, not as if each were judged alone.
        let both = shown(|key| match key {
            "lease-default" => Some("2h".to_owned()),
            "lease-max" => Some("1h".to_owned()),
            _ => None,
        });
        assert_eq!(both["lease-default"], "2h");
        assert_eq!(both["lease-max"], "1h");
        // Valid values are shown as the limits the hub would run with, only when they differ.
        let fine = shown(|key| match key {
            "lease-default" => Some("30m".to_owned()),
            "lease-max" => Some("2h".to_owned()),
            "queue-per-mac" => Some("32".to_owned()),
            _ => None,
        });
        assert_eq!(fine["lease-default"], "30m");
        assert_eq!(fine["lease-max"], "2h");
        assert!(!fine.contains_key("queue-per-mac"));
    }

    #[test]
    fn every_range_is_written_once_and_the_table_and_the_limits_agree_on_it() {
        for (key, below, above) in [
            ("lease-default", LEASE_DEFAULT, LEASE_DEFAULT),
            ("lease-max", LEASE_MAX, LEASE_MAX),
            ("lease-idle", LEASE_IDLE, LEASE_IDLE),
            ("queue-per-mac", QUEUE_PER_MAC, QUEUE_PER_MAC),
            ("queue-per-account", QUEUE_PER_ACCOUNT, QUEUE_PER_ACCOUNT),
            (
                "devices-per-account",
                DEVICES_PER_ACCOUNT,
                DEVICES_PER_ACCOUNT,
            ),
            (
                "ios-devices-per-account",
                DEVICES_PER_ACCOUNT,
                DEVICES_PER_ACCOUNT,
            ),
            (
                "android-devices-per-account",
                DEVICES_PER_ACCOUNT,
                DEVICES_PER_ACCOUNT,
            ),
            ("booking-records", BOOKING_RECORDS, BOOKING_RECORDS),
            (
                "booking-records-max",
                BOOKING_RECORDS_MAX,
                BOOKING_RECORDS_MAX,
            ),
            (
                "inspection-release-wait",
                INSPECTION_RELEASE_WAIT,
                INSPECTION_RELEASE_WAIT,
            ),
            ("removed-devices", REMOVED_DEVICES, REMOVED_DEVICES),
            ("admission-timeout", ADMISSION_TIMEOUT, ADMISSION_TIMEOUT),
            ("recording-limit", RECORDING_LIMIT, RECORDING_LIMIT),
            ("host-reply-wait", HOST_REPLY_WAIT, HOST_REPLY_WAIT),
            ("queue-wait", QUEUE_WAIT, QUEUE_WAIT),
            ("queue-wait-max", QUEUE_WAIT_MAX, QUEUE_WAIT_MAX),
            ("load-history", LOAD_HISTORY, LOAD_HISTORY),
            ("build-unpacked-max", BUILD_UNPACKED_MAX, BUILD_UNPACKED_MAX),
            ("min-free-disk", MIN_FREE_DISK, MIN_FREE_DISK),
        ] {
            let setting = find(key).unwrap();
            let seconds = !matches!(
                key,
                "queue-per-mac"
                    | "queue-per-account"
                    | "devices-per-account"
                    | "ios-devices-per-account"
                    | "android-devices-per-account"
                    | "booking-records-max"
                    | "recording-limit"
                    | "load-history"
                    | "build-unpacked-max"
                    | "min-free-disk"
            );
            let text = |value: u64| {
                if seconds {
                    format!("{value}s")
                } else {
                    value.to_string()
                }
            };
            let (min, max) = (below.0, above.1);
            for outside in [min.checked_sub(1), Some(max + 1)].into_iter().flatten() {
                let table = (setting.check)(&text(outside), &option(setting));
                let limits =
                    Limits::from_values(|k| (k == key).then(|| (text(outside), option_label(key))));
                assert!(table.is_err() && limits.is_err(), "{key} {outside}");
            }
        }
    }

    #[test]
    fn what_a_setting_says_of_its_value_is_what_its_check_takes() {
        for setting in TABLE {
            let takes = |text: &str| (setting.check)(text, setting.key).is_ok();
            for word in setting.words {
                assert!(takes(word), "{} takes {word}", setting.key);
            }
            let bounds = |least: u64, most: u64, text: &dyn Fn(u64) -> String| {
                assert!(takes(&text(least)) && takes(&text(most)), "{}", setting.key);
                assert!(!takes(&text(most + 1)), "{} above", setting.key);
                if let Some(below) = least.checked_sub(1) {
                    assert!(!takes(&text(below)), "{} below", setting.key);
                }
            };
            match setting.form {
                Form::Count(least, most) => bounds(least, most, &|value| value.to_string()),
                Form::Span(least, most) => bounds(least, most, &|value| format!("{value}s")),
                Form::Days(least, most) => bounds(least, most, &|value| format!("{value}d")),
                Form::Size(least, most) => bounds(least, most, &|value| value.to_string()),
                Form::Flag => {
                    assert!(
                        takes("on") && takes("off") && !takes("yes"),
                        "{}",
                        setting.key
                    );
                }
                Form::Choice => {
                    assert!(
                        setting.words.len() > 1 && !takes("neither"),
                        "{}",
                        setting.key
                    );
                }
                // Which entries only the check knows.
                Form::List => assert!(!takes("no such entry;"), "{}", setting.key),
                Form::Path | Form::Address | Form::Program => {}
                Form::Text => panic!("{} does not say what its value is", setting.key),
            }
            // A count or a length that has a word for none says so.
            for word in ["off", "auto", "any", "none"] {
                if !matches!(setting.form, Form::Path | Form::Address | Form::Flag) {
                    assert_eq!(
                        takes(word),
                        setting.words.contains(&word),
                        "{} {word}",
                        setting.key
                    );
                }
            }
        }
    }

    #[test]
    fn nothing_that_names_a_path_an_address_or_a_program_is_changed_from_afar() {
        for setting in TABLE {
            let reaches = matches!(setting.form, Form::Path | Form::Address | Form::Program);
            assert_eq!(setting.local_only, reaches, "{}", setting.key);
            assert!(!setting.path || reaches, "{}", setting.key);
            // Whatever the file cannot hold cannot be changed there either.
            assert!(setting.file || setting.local_only, "{}", setting.key);
            assert!(
                !setting.off_only || setting.form == Form::Flag,
                "{}",
                setting.key
            );
        }
        let off_only: Vec<&str> = (TABLE.iter().filter(|setting| setting.off_only))
            .map(|setting| setting.key)
            .collect();
        assert_eq!(
            off_only,
            ["admin-tokens", "cli-logins", "web-administration"]
        );
    }

    #[test]
    fn an_option_that_stands_in_the_way_of_the_files_default_is_named() {
        let error = Limits::from_values(|key| match key {
            "lease-default" => Some(("2h".into(), file_label("lease-default"))),
            "lease-max" => Some(("1h".into(), option_label("lease-max"))),
            _ => None,
        })
        .unwrap_err();
        assert!(
            error.contains("lease-default in settings.json (2h)"),
            "{error}"
        );
        assert!(error.contains("--lease-max (1h)"), "{error}");
    }

    #[test]
    fn a_message_that_ends_with_a_full_stop_does_not_get_a_second_one() {
        let (path, _state) = folder("stop");
        let file = path.join(FILE);
        // The first check's own message has a full stop, the second one's has none.
        for entry in [r#""public-origin":"nowhere""#, r#""queue-per-mac":0"#] {
            std::fs::write(&file, format!(r#"{{"version":1,"settings":{{{entry}}}}}"#)).unwrap();
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .unwrap();
            let error = read(&path).unwrap_err();
            assert!(!error.contains(".."), "{error}");
            assert!(error.ends_with('.'), "{error}");
        }
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_change_made_between_the_start_reading_the_file_and_following_it_is_applied() {
        let (path, state) = folder("between");
        update(&state, |values| {
            values.insert("queue-per-mac".into(), "8".into());
            Ok(())
        })
        .unwrap();
        // The hub looks at the file, reads it...
        let seen = fingerprint(&path);
        let read_at_start = read(&path).unwrap();
        assert_eq!(read_at_start["queue-per-mac"], "8");
        let limits = Limits::from_values(|key| {
            read_at_start
                .get(key)
                .map(|text| (text.clone(), file_label(key)))
        })
        .unwrap();
        // ...and the file changes before the hub marks it.
        update(&state, |values| {
            values.insert("queue-per-mac".into(), "9".into());
            Ok(())
        })
        .unwrap();
        let mut live = Live::new(Applied {
            limits,
            seen: Some(seen),
            ..Applied::default()
        });
        live.mark(&path);
        match live.follow(&path) {
            Followed::Applied { limits, restart } => {
                assert_eq!(limits, vec!["queue-per-mac".to_owned()]);
                assert!(restart.is_empty());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(live.limits().queue_per_mac, 9);
        // Nothing moved: a change of the file that leaves every limit as it was says so.
        update(&state, |values| {
            values.insert("queue-per-mac".into(), "9".into());
            values.insert("queue-per-account".into(), "4".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(
            live.follow(&path),
            Followed::Applied {
                limits: vec![],
                restart: vec![]
            }
        );
        assert_eq!(live.follow(&path), Followed::Same);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_running_hub_takes_a_new_program_only_when_nobody_else_can_change_it() {
        use std::os::unix::fs::PermissionsExt;
        let (path, state) = folder("program");
        let program = path.join("admit");
        std::fs::write(&program, "#!/bin/sh\necho {}\n").unwrap();
        let mode = |mode: u32| {
            std::fs::set_permissions(&program, PermissionsExt::from_mode(mode)).unwrap();
        };
        mode(0o722);
        let mut live = Live::default();
        live.mark(&path);
        let list = json!([program, "--strict"]).to_string();
        update(&state, |values| {
            values.insert("admission-command".into(), list.clone());
            Ok(())
        })
        .unwrap();
        // The file keeps the list as a list, and reads it back.
        let text = std::fs::read_to_string(path.join(FILE)).unwrap();
        let file: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(file["settings"]["admission-command"][1], "--strict");
        assert_eq!(read(&path).unwrap()["admission-command"], list);

        match live.follow(&path) {
            Followed::Refused(why) => {
                assert!(why.contains("chmod go-w"), "{why}");
                assert!(!why.contains(path.to_str().unwrap()), "{why}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(live.follow(&path), Followed::StillRefused);
        assert!(live.admission_program().is_none());
        // Only the program changes, not the settings file.
        mode(0o700);
        assert_eq!(
            live.follow(&path),
            Followed::Applied {
                limits: vec!["admission-command".to_owned()],
                restart: vec![]
            }
        );
        assert!(live.admission_program().is_some());
        assert!(!live.shown().contains_key("admission-command"));
        update(&state, |values| {
            values.remove("admission-command");
            Ok(())
        })
        .unwrap();
        assert!(matches!(live.follow(&path), Followed::Applied { .. }));
        assert!(live.admission_program().is_none());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_running_hub_notices_the_chmod_its_message_asks_for() {
        let (path, _state) = folder("chmod");
        let mut live = Live::default();
        live.mark(&path);
        let file = path.join(FILE);
        let mode = |mode: u32| {
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(mode))
                .unwrap();
        };
        std::fs::write(&file, r#"{"version":1,"settings":{"queue-per-mac":8}}"#).unwrap();
        mode(0o644);
        match live.follow(&path) {
            Followed::Refused(why) => assert!(why.contains("run chmod 600"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(live.follow(&path), Followed::Same);
        // Only the mode changes, not a byte of the file.
        std::thread::sleep(std::time::Duration::from_millis(20));
        mode(0o600);
        assert_eq!(
            live.follow(&path),
            Followed::Applied {
                limits: vec!["queue-per-mac".to_owned()],
                restart: vec![]
            }
        );
        assert_eq!(live.limits().queue_per_mac, 8);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn repairing_one_fault_of_the_file_tells_the_next_one() {
        let (path, _state) = folder("next-fault");
        let mut live = Live::default();
        live.mark(&path);
        let file = path.join(FILE);
        let mode = |mode: u32| {
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(mode))
                .unwrap();
        };
        let typo = r#"{"version":1,"settings":{"queue-per-mc":8}}"#;
        std::fs::write(&file, typo).unwrap();
        mode(0o644);
        assert!(matches!(live.follow(&path), Followed::Refused(_)));
        std::thread::sleep(std::time::Duration::from_millis(20));
        mode(0o600);
        match live.follow(&path) {
            Followed::Refused(why) => assert!(why.contains("queue-per-mc"), "{why}"),
            other => panic!("{other:?}"),
        }
        // The same fault written again is not news.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&file, typo).unwrap();
        assert_eq!(live.follow(&path), Followed::StillRefused);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_setting_that_needs_a_restart_is_named_as_waiting_for_one() {
        let (path, state) = folder("restart");
        let mut live = Live::new(Applied::default());
        live.mark(&path);
        update(&state, |values| {
            values.insert("session-grace".into(), "30s".into());
            Ok(())
        })
        .unwrap();
        match live.follow(&path) {
            Followed::Applied { limits, restart } => {
                assert!(limits.is_empty(), "{limits:?}");
                assert_eq!(restart, vec!["session-grace".to_owned()]);
            }
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn only_a_restart_that_would_change_something_is_named() {
        let (path, state) = folder("restart-needed");
        let set = |pairs: &[(&str, &str)]| {
            update(&state, |values| {
                values.clear();
                values.extend(
                    pairs
                        .iter()
                        .map(|(key, text)| ((*key).to_owned(), (*text).to_owned())),
                );
                Ok(())
            })
            .unwrap();
        };
        set(&[("web-root", "/Users/someone/web"), ("load-limit", "70")]);
        let mut live = Live::new(Applied {
            pinned: [("listen", "127.0.0.1:1".to_owned())].into(),
            file: [
                ("web-root", "/Users/someone/web".to_owned()),
                ("load-limit", "70".to_owned()),
            ]
            .into(),
            ..Applied::default()
        });
        live.mark(&path);
        let mut waiting = || match live.follow(&path) {
            Followed::Applied { restart, .. } => restart,
            other => panic!("{other:?}"),
        };
        // The folder in use is not waiting, and neither is what an option gave.
        set(&[
            ("web-root", "/Users/someone/web"),
            ("load-limit", "70"),
            ("listen", "127.0.0.1:2"),
            ("queue-per-mac", "8"),
        ]);
        assert!(waiting().is_empty());
        // One that was removed is.
        set(&[("web-root", "/Users/someone/web")]);
        assert_eq!(waiting(), vec!["load-limit".to_owned()]);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_file_with_several_faults_is_repaired_one_at_a_time_but_a_new_fault_is_refused() {
        let (path, state) = folder("faults");
        let file = path.join(FILE);
        std::fs::write(
            &file,
            r#"{"version":1,"settings":{"future":"1","queue-per-mac":"0"}}"#,
        )
        .unwrap();
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        update(&state, |values| {
            values.remove("future");
            Ok(())
        })
        .unwrap();
        assert!(
            update(&state, |values| {
                values.insert("queue-per-account".into(), "65".into());
                Ok(())
            })
            .is_err()
        );
        update(&state, |values| {
            values.insert("queue-per-mac".into(), "3".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(read(&path).unwrap()["queue-per-mac"], "3");
        std::fs::remove_dir_all(path).unwrap();
    }
}
