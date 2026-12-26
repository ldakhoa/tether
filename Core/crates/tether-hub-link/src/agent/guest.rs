//! What a job may do inside the device it holds, besides touching it: its apps and their
//! permissions and preferences, its settings and location, the events it receives, and its logs
//! and crash reports.
//!
//! Each step names a typed operation, never a command. A program that a simulator starts is a
//! process of the Mac, with the files of the Mac's user, so a held device takes no `simctl`
//! arguments. The names and arguments are those of the tools a person uses on the Mac. This side
//! checks types, lengths and counts before anything is sent; the Mac parses each step again with
//! the tool's own rules.

use ring::digest::{SHA256, digest};
use serde_json::{Map, Value, json};

use super::exact_app_id;

pub mod hide;

/// What a hub says for a Mac that does not list [`crate::protocol::FEATURE_GUEST_TOOLS`].
pub const TOO_OLD: &str = "This Mac is too old for this step inside the device. Update Tether on the Mac. Nothing was sent.";

/// The Mac's answers. Only these fixed sentences leave the Mac when a step fails.
pub const NEEDS_APPROVAL: &str = "Nobody at the Mac could approve this step, so it did not run. The Mac asks a person each time for it: run `tether serve` there in a terminal someone watches, or keep the Tether app open.";
/// The same on a machine whose device serves one hold and is then deleted.
pub const NOBODY_AT_A_WORKER: &str = "This step needs a person's yes each time, and nobody is at a disposable worker to give it, so it did not run. The next lease begins with a clean device.";
pub const DECLINED: &str =
    "The Mac declined this step or the hold ended. Nothing was changed on the device.";
pub const UNANSWERED: &str =
    "Nobody at the Mac answered the request in time. Nothing was changed on the device.";
pub const NOT_AN_INSTALLED_APP: &str = "Only an app a person installed can be changed. This one is a system app, is not installed on the device, or its app list could not be read. Nothing was changed.";
pub const CANNOT_PUT_BACK: &str = "This device stays on the Mac after the hold, and its present value could not be read, so the step could not be undone for the next person. Nothing was changed.";
pub const LOCATION_UNAVAILABLE: &str = "The emulator could not confirm its location. Check that Location is on in Android Settings and try again.";
pub const TOO_MANY_CHANGES: &str = "This hold changed as many different things as a Mac puts back for one hold. Nothing was changed. Release the device and take it again.";
pub const NO_RECORD: &str = "The Mac could not write down what this step changes, so it could not undo it after the hold. Nothing was changed. Check the Mac's free space and try again.";
pub const NOT_ON_A_LAB_PHONE: &str =
    "Not available on a lab phone: only a simulator or an emulator takes this step.";
pub const ARGUMENTS: &str = "The device does not take these values. Check the step's arguments.";
pub const CANCELLED: &str = "Cancelled.";
pub const NOT_THIS_DEVICE: &str =
    "This device does not have this step. `settings` lists what it can change.";
pub const SANDBOX_LOGS: &str = "System logs are unavailable in the simulator sandbox.";
pub const NO_SUCH_REPORT: &str =
    "No such crash report from this hold. List the reports first and use an id from that list.";
pub const NO_REPORT_YET: &str =
    "No crash report of this hold yet. A report can take a minute to be written after a crash.";
pub const MAY_NOT_NOTIFY: &str = "The app is not allowed to show notifications on this device yet. Grant it the `notifications` permission, then send the notification again.";
pub const TOO_LARGE: &str =
    "The answer is larger than a held device may send. Ask for less at a time.";
pub const FAILED: &str =
    "The step failed on the device. Check that the device is on and the app is installed.";

/// The most apps one list names. The answer says `"cut": true` when there were more.
pub const MAX_APPS: usize = 500;
/// The most log text and the most of one crash report that leave the Mac in one answer.
pub const MAX_LOG_BYTES: usize = 1024 * 1024;
pub const MAX_REPORT_BYTES: usize = 256 * 1024;
/// The most of an app's preferences in one answer.
pub const MAX_DEFAULTS_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Reads the device's apps or settings.
    Read,
    /// Changes the device or an app on it.
    Change,
    /// Reads logs or crash reports, which hold what apps wrote.
    Evidence,
}

/// How a value is checked before it is sent.
#[derive(Clone, Copy, Debug)]
enum Check {
    /// Text of 1 to this many bytes on one line.
    Text(usize),
    /// As [`Self::Text`], and nothing at all, which shows nothing.
    Label(usize),
    /// Text of 1 to this many bytes; new lines are kept.
    Lines(usize),
    /// An exact bundle ID or package name, so never a path.
    App,
    /// A preferences domain: the app itself or an app group.
    Domain,
    /// A crash report's id, as the list gives it.
    Report,
    Zone,
    Words(&'static [&'static str]),
    Whole(i64, i64),
    Number(f64, f64),
    Flag,
    /// Text, a number or a yes or no.
    Setting,
    /// Any JSON but null, of up to this many bytes.
    Json(usize),
    /// A JSON object of up to this many bytes.
    Object(usize),
    Route,
}

struct Field {
    name: &'static str,
    required: bool,
    check: Check,
}

const fn needs(name: &'static str, check: Check) -> Field {
    Field {
        name,
        required: true,
        check,
    }
}

const fn takes(name: &'static str, check: Check) -> Field {
    Field {
        name,
        required: false,
        check,
    }
}

struct Step {
    name: &'static str,
    kind: Kind,
    /// Whether the Mac's tool is asked for its JSON form.
    json: bool,
    fields: &'static [Field],
}

const fn step(name: &'static str, kind: Kind, json: bool, fields: &'static [Field]) -> Step {
    Step {
        name,
        kind,
        json,
        fields,
    }
}

const APP: Field = needs("bundle_id", Check::App);
const DOMAIN: Field = takes("domain", Check::Domain);

/// The services of `set_app_permission`.
pub const PERMISSIONS: &[&str] = &[
    "all",
    "calendar",
    "contacts-limited",
    "contacts",
    "location",
    "location-always",
    "photos-add",
    "photos",
    "media-library",
    "microphone",
    "motion",
    "reminders",
    "siri",
    "camera",
    "notifications",
    "notifications-critical",
    "photos-limited",
    "speech",
    "face-id",
    "user-tracking",
    "home-kit",
];

const STEPS: &[Step] = &[
    step(
        "list_apps",
        Kind::Read,
        true,
        &[
            takes("include_system", Check::Flag),
            takes("running_only", Check::Flag),
        ],
    ),
    step("get_foreground_app", Kind::Read, false, &[]),
    step("uninstall_app", Kind::Change, false, &[APP]),
    step(
        "set_app_permission",
        Kind::Change,
        false,
        &[
            APP,
            needs("action", Check::Words(&["grant", "revoke", "reset"])),
            needs("service", Check::Words(PERMISSIONS)),
        ],
    ),
    step("list_app_permissions", Kind::Read, false, &[APP]),
    step(
        "get_user_defaults",
        Kind::Read,
        true,
        &[APP, DOMAIN, takes("key", Check::Text(512))],
    ),
    step(
        "set_user_default",
        Kind::Change,
        false,
        &[
            APP,
            DOMAIN,
            needs("key", Check::Text(512)),
            needs("value", Check::Json(48 * 1024)),
            takes(
                "type",
                Check::Words(&[
                    "string",
                    "integer",
                    "real",
                    "bool",
                    "date",
                    "data",
                    "array",
                    "dictionary",
                ]),
            ),
        ],
    ),
    step(
        "delete_user_default",
        Kind::Change,
        false,
        &[APP, DOMAIN, needs("key", Check::Text(512))],
    ),
    step("get_device_settings", Kind::Read, true, &[]),
    step(
        "set_device_setting",
        Kind::Change,
        false,
        &[
            needs("setting", Check::Text(64)),
            needs("value", Check::Setting),
        ],
    ),
    step(
        "set_device_language",
        Kind::Change,
        false,
        &[
            takes("language", Check::Text(16)),
            takes("region", Check::Text(16)),
            takes("locale", Check::Text(32)),
        ],
    ),
    step(
        "set_time_zone",
        Kind::Change,
        false,
        &[needs("zone", Check::Zone)],
    ),
    step(
        "set_location",
        Kind::Change,
        false,
        &[
            needs("latitude", Check::Number(-90.0, 90.0)),
            needs("longitude", Check::Number(-180.0, 180.0)),
        ],
    ),
    step("clear_location", Kind::Change, false, &[]),
    step(
        "play_route",
        Kind::Change,
        false,
        &[
            needs("points", Check::Route),
            takes("speed", Check::Number(0.1, 1000.0)),
        ],
    ),
    step(
        "set_status_bar",
        Kind::Change,
        false,
        &[
            takes("time", Check::Text(32)),
            takes("data_network", Check::Text(16)),
            takes("wifi_mode", Check::Text(16)),
            takes("wifi_bars", Check::Whole(0, 3)),
            takes("cellular_mode", Check::Text(16)),
            takes("cellular_bars", Check::Whole(0, 4)),
            takes("operator_name", Check::Label(64)),
            takes("battery_state", Check::Text(16)),
            takes("battery_level", Check::Whole(0, 100)),
            takes("clean", Check::Flag),
        ],
    ),
    step("clear_status_bar", Kind::Change, false, &[]),
    step("reset_keychain", Kind::Change, false, &[]),
    step("simulate_memory_warning", Kind::Change, false, &[]),
    step(
        "simulate_biometric",
        Kind::Change,
        false,
        &[
            needs("sensor", Check::Words(&["face_id", "touch_id"])),
            needs(
                "action",
                Check::Words(&["enroll", "unenroll", "match", "nonmatch"]),
            ),
        ],
    ),
    step(
        "send_push_notification",
        Kind::Change,
        false,
        &[APP, needs("payload", Check::Object(8 * 1024))],
    ),
    step(
        "incoming_call",
        Kind::Change,
        false,
        &[
            needs("action", Check::Words(&["ring", "end"])),
            needs("number", Check::Text(16)),
        ],
    ),
    step(
        "incoming_sms",
        Kind::Change,
        false,
        &[
            needs("number", Check::Text(16)),
            needs("text", Check::Lines(2000)),
        ],
    ),
    step(
        "read_logs",
        Kind::Evidence,
        true,
        &[
            takes("process", Check::Text(255)),
            takes("subsystem", Check::Text(255)),
            takes("text", Check::Text(512)),
            takes(
                "level",
                Check::Words(&["debug", "info", "notice", "error", "fault"]),
            ),
            takes("last_seconds", Check::Whole(1, 86_400)),
            takes("limit", Check::Whole(1, 1000)),
        ],
    ),
    step(
        "list_crash_reports",
        Kind::Evidence,
        true,
        &[
            takes(
                "kind",
                Check::Words(&["crash", "hang", "diagnostic", "all"]),
            ),
            takes("app", Check::Text(255)),
            takes("limit", Check::Whole(1, 200)),
            takes("wait_seconds", Check::Whole(0, 120)),
        ],
    ),
    step(
        "read_crash_report",
        Kind::Evidence,
        true,
        &[
            takes("id", Check::Report),
            takes("latest", Check::Flag),
            takes("app", Check::Text(255)),
            takes("wait_seconds", Check::Whole(0, 120)),
            takes("raw", Check::Flag),
        ],
    ),
];

/// The names of the steps, in the order the guides list them.
pub fn names() -> impl Iterator<Item = &'static str> {
    STEPS.iter().map(|step| step.name)
}

/// The arguments of `tool`, each with whether the step needs it.
pub fn arguments(tool: &str) -> impl Iterator<Item = (&'static str, bool)> {
    let fields = find(tool).into_iter().flat_map(|step| step.fields);
    fields.map(|field| (field.name, field.required))
}

/// What `tool` does, or none when it is not one of these steps.
pub fn kind(tool: &str) -> Option<Kind> {
    find(tool).map(|step| step.kind)
}

/// Whether `tool` only reads, so its answer waits until the hold is confirmed once more.
pub fn reads(tool: &str) -> bool {
    matches!(kind(tool), Some(Kind::Read | Kind::Evidence))
}

fn find(tool: &str) -> Option<&'static Step> {
    STEPS.iter().find(|step| step.name == tool)
}

/// The Mac's tool and its arguments for a step, or none when the step is unknown or an argument
/// is missing, unknown, of another type or too long. A `device` is never taken: the hold names it.
pub fn operation(
    tool: &str,
    arguments: &Map<String, Value>,
) -> Option<(&'static str, Map<String, Value>)> {
    let step = find(tool)?;
    let known = arguments
        .keys()
        .all(|key| step.fields.iter().any(|field| field.name == key));
    let fits = step
        .fields
        .iter()
        .all(|field| match arguments.get(field.name) {
            None => !field.required,
            Some(value) => field.check.accepts(value),
        });
    if !known || !fits || !together(tool, arguments) {
        return None;
    }
    let mut arguments = arguments.clone();
    if step.json {
        arguments.insert("format".into(), json!("json"));
    }
    Some((step.name, arguments))
}

/// What is wrong with the arguments of a step, for the caller who wrote them, or none when
/// [`operation`] takes them. It names arguments and never repeats a value.
pub fn complaint(tool: &str, arguments: &Map<String, Value>) -> Option<String> {
    let Some(step) = find(tool) else {
        return Some("There is no such step.".into());
    };
    if let Some(key) = arguments
        .keys()
        .find(|key| step.fields.iter().all(|field| field.name != *key))
    {
        return Some(if key.len() <= 64 && !key.chars().any(char::is_control) {
            format!("This step takes no `{key}`.")
        } else {
            "This step does not take one of these arguments.".into()
        });
    }
    for field in step.fields {
        let name = field.name;
        match (arguments.get(name), field.check) {
            (None, _) if field.required => return Some(format!("`{name}` is missing.")),
            (Some(value), check) if !check.accepts(value) => {
                return Some(match check {
                    Check::Words(words) => format!("`{name}` is one of: {}.", words.join(", ")),
                    Check::Whole(least, most) => {
                        format!("`{name}` is a whole number from {least} to {most}.")
                    }
                    Check::Number(least, most) => {
                        format!("`{name}` is a number from {least} to {most}.")
                    }
                    Check::App => format!("`{name}` is a full bundle ID or package name."),
                    _ => format!("`{name}` does not take this value."),
                });
            }
            _ => {}
        }
    }
    (!together(tool, arguments)).then(|| {
        match tool {
            "set_device_language" => "Give a locale alone, or a language, a region or both.",
            "set_device_setting" => "The posture of a held device is set with a flow's fold step.",
            "set_status_bar" => "Say what the status bar shows.",
            "get_user_defaults" | "set_user_default" | "delete_user_default" => {
                "`domain` is the app itself or an app group, group.com.example.app for example."
            }
            "send_push_notification" => "The payload names another app than `bundle_id`.",
            _ => "Give the `id` of a report, or `latest` with `app` and `wait_seconds`.",
        }
        .into()
    })
}

/// The rules between the arguments of one step.
fn together(tool: &str, arguments: &Map<String, Value>) -> bool {
    let has = |key: &str| arguments.contains_key(key);
    match tool {
        "set_device_language" => {
            if has("locale") {
                arguments.len() == 1
            } else {
                !arguments.is_empty()
            }
        }
        // `fold` sets the posture of a held device.
        "set_device_setting" => !matches!(
            arguments.get("setting").and_then(Value::as_str),
            Some("posture" | "hinge_angle")
        ),
        "set_status_bar" => !arguments.is_empty(),
        "get_user_defaults" | "set_user_default" | "delete_user_default" => {
            match arguments.get("domain").and_then(Value::as_str) {
                None => true,
                Some(domain) => {
                    domain.starts_with("group.")
                        || arguments.get("bundle_id").and_then(Value::as_str) == Some(domain)
                }
            }
        }
        // The payload may name its app too. Two different names would leave it open which one
        // gets the notification.
        "send_push_notification" => arguments["payload"]
            .get("Simulator Target Bundle")
            .is_none_or(|named| Some(named) == arguments.get("bundle_id")),
        "read_crash_report" => {
            let latest = arguments.get("latest") == Some(&Value::Bool(true));
            latest != has("id") && (latest || !(has("app") || has("wait_seconds")))
        }
        _ => true,
    }
}

impl Check {
    fn accepts(self, value: &Value) -> bool {
        let line = |limit: usize| {
            value.as_str().is_some_and(|text| {
                (1..=limit).contains(&text.len())
                    && !text.trim().is_empty()
                    && !text.chars().any(char::is_control)
            })
        };
        let sized = |limit: usize| value.to_string().len() <= limit;
        match self {
            Self::Text(limit) => line(limit),
            Self::Label(limit) => value == "" || line(limit),
            Self::Lines(limit) => value.as_str().is_some_and(|text| {
                (1..=limit).contains(&text.len())
                    && !text.chars().any(|c| c.is_control() && c != '\n')
            }),
            Self::App => value.as_str().is_some_and(exact_app_id),
            // An app group is spelled like an app ID and may have more parts.
            Self::Domain => value.as_str().is_some_and(exact_app_id),
            Self::Report => value.as_str().is_some_and(is_report_id),
            Self::Zone => value.as_str().is_some_and(|zone| {
                zone.len() <= 128
                    && zone.split('/').all(|part| {
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-+_".contains(&b))
                    })
            }),
            Self::Words(words) => value.as_str().is_some_and(|word| words.contains(&word)),
            Self::Whole(least, most) => value
                .as_i64()
                .is_some_and(|number| (least..=most).contains(&number)),
            Self::Number(least, most) => value
                .as_f64()
                .is_some_and(|number| (least..=most).contains(&number)),
            Self::Flag => value.is_boolean(),
            Self::Setting => value.is_boolean() || value.is_number() || line(64),
            Self::Json(limit) => !value.is_null() && sized(limit),
            Self::Object(limit) => value.is_object() && sized(limit),
            Self::Route => value.as_array().is_some_and(|points| {
                (2..=500).contains(&points.len())
                    && points.iter().all(|point| {
                        point.as_object().is_some_and(|point| {
                            let at = |key: &str, limit: f64| {
                                point
                                    .get(key)
                                    .and_then(Value::as_f64)
                                    .is_some_and(|number| number.abs() <= limit)
                            };
                            point.len() == 2 && at("latitude", 90.0) && at("longitude", 180.0)
                        })
                    })
            }),
        }
    }
}

/// The id a job sees for the crash report the Mac knows as `native`. The device's own ids can be
/// paths on the Mac, so the Mac sends a digest and finds the report again from it.
pub fn report_id(native: &str) -> String {
    digest(&SHA256, native.as_bytes()).as_ref()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `text` has the form of a [`report_id`].
pub fn is_report_id(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The local tools a held device does not offer, by what a caller asks for, and what to use
/// instead.
const NOT_OFFERED: &[(&[&str], &str)] = &[
    (
        &[
            "get_clipboard",
            "set_clipboard",
            "copy_selection",
            "paste_text",
            "get_pasteboard",
        ],
        "A held device does not offer its clipboard, which a simulator can share with the Mac. Type the text, or put it in a file of the hold.",
    ),
    (
        &[
            "set_camera_feed",
            "get_camera_feed",
            "list_cameras",
            "simulate_media",
        ],
        "A held device does not take camera or microphone feeds, which come from files or cameras of the Mac.",
    ),
    (
        &[
            "network_start",
            "network_stop",
            "network_status",
            "network_requests",
            "network_request",
            "network_clear",
            "network_export_har",
            "network_set_conditions",
        ],
        "Network requests are not read from a held device. Run a flow with network evidence instead.",
    ),
    (
        &[
            "add_media",
            "import_contacts",
            "list_app_files",
            "read_app_file",
            "write_app_file",
            "download_app_data",
        ],
        "A held device takes no path of the Mac. Send files through the hold's own folder: `tether-fleet device files put`, then `files push-app` or `files add-media`, and `files pull-app` to get one back.",
    ),
    (
        &[
            "create_simulator",
            "clone_simulator",
            "erase_simulator",
            "erase_device",
            "delete_simulator",
            "rename_simulator",
            "duplicate_emulator",
            "edit_emulator",
            "wipe_emulator_data",
        ],
        "A hold covers one device and does not create, erase, copy, rename or delete devices. Ask the hub for another device.",
    ),
    (
        &[
            "list_emulator_snapshots",
            "save_emulator_snapshot",
            "load_emulator_snapshot",
            "delete_emulator_snapshot",
        ],
        "A held device does not offer snapshots. Clear the app's data to start from the beginning.",
    ),
    (
        &["simctl", "adb", "spawn", "run_command"],
        "A held device takes no simctl or adb arguments. The device control guide lists the step for each of them, and an Android emulator that is deleted with its hold runs commands with `tether-fleet device shell`.",
    ),
];

/// The local tools with a sentence of their own for a held device ([`not_offered`]).
pub fn never_offered() -> impl Iterator<Item = &'static str> {
    NOT_OFFERED.iter().flat_map(|(tools, _)| *tools).copied()
}

/// What to say to a request for something a held device never offers, or none.
pub fn not_offered(tool: &str) -> Option<&'static str> {
    NOT_OFFERED
        .iter()
        .find(|(tools, _)| tools.contains(&tool))
        .map(|(_, sentence)| *sentence)
}

#[cfg(test)]
mod tests;
