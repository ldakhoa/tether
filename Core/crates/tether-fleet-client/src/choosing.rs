//! What a command asks the hub for instead of one named device: the options that say what the
//! device must be, how its services must run and how the booking is labelled.
//!
//! The request is read here with the hub's own code ([`tether_hub_link::choice`]), so what a
//! command accepts the hub does not refuse for its shape. The hub chooses the device.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::baseline::report;
use tether_hub_link::choice::{self, Candidate, Match};
use tether_hub_link::device_filter::BASELINE_RULE;
use tether_hub_link::refusal::Code;

use crate::flow;
use crate::http_client::HttpClient;
use crate::problem::Problem;
use crate::spec::{Opt, Parsed};

/// The hub books by what a device must be, and reads `serviceTier` and `label`.
pub const BY_MATCH: &str = "booking-match";
/// The hub books devices of which nothing is kept, and reads `retention`.
pub const KEEPS_NOTHING: &str = "booking-retention";
/// The hub reads `imageTag` in what a device must be.
pub const BY_IMAGE_TAG: &str = "booking-image-tag";
/// The hub may have a device made for a booking, and reads `create` in what a device must be.
pub const CREATES: &str = "booking-create";
/// The hub may have a Mac install the system a booking names, and reads `allowDownload`.
pub const DOWNLOADS: &str = "booking-download";
/// The hub hands one booking to somebody else.
pub const HANDOVER: &str = "booking-handover";
/// The hub reads a device's plain name and a system as a person writes it, and lets a booking wait
/// until it is its turn.
pub const BORROWS: &str = "booking-borrow";
/// The hub keeps `meta` with a booking.
pub const META: &str = "booking-meta";

pub const BOOKING_META: Opt = Opt::value(
    "booking-meta",
    "key=value",
    "Keep a short pair such as ticket=QA-1 with the booking, shown to you and to administrators. Repeatable, at most 8.",
);

pub const OS_VERSION: Opt = Opt::value(
    "os-version",
    "version",
    "Exactly this OS version; not with --min-os or --max-os.",
);
pub const FORM: Opt = Opt::value("form", "form", "The form factor, such as phone or tablet.");
pub const IMAGE_TAG: Opt = Opt::value(
    "image-tag",
    "tag",
    "Only a disposable Android device with this kind of system image, such as google_apis.",
);
pub const IMAGE: Opt = Opt::value(
    "image",
    "name",
    "Only a disposable device made from this image.",
);
pub const BASELINE: Opt = Opt::value(
    "baseline",
    "name[@version]",
    "Only a disposable device that starts from this baseline; else TETHER_FLEET_BASELINE. A name means its newest version.",
);
/// The baseline of a request that names neither one nor a device.
pub const BASELINE_VARIABLE: &str = "TETHER_FLEET_BASELINE";
pub const CREATE: Opt = Opt::flag(
    "create",
    "When no device fits, have a Mac make one that is deleted afterwards. devices catalog lists what could be made.",
);
pub const ALLOW_DOWNLOAD: Opt = Opt::flag(
    "allow-download",
    "When no Mac has the system for a device to make, let one install it first. It takes long, and the hub and the Mac must allow it. Name one exact version.",
);
pub const DOWNLOAD_RULE: &str = "To let a Mac install the system, name one exact version, such as 27.1, or api35 for Android: not the newest, a range or none.";
pub const RETENTION: Opt = Opt::value(
    "retention",
    "none",
    "none: only a device that is deleted afterwards, and nothing of it is recorded, shared or stored.",
);
pub const LABEL_HELP: &str =
    "How this booking shows in the lists of bookings, up to 80 characters.";

/// The options of a [`Match`], beside `--platform`, `--kind` and `--require`, which each command
/// describes itself.
pub const OPTIONS: &[Opt] = &[
    flow::MODEL,
    OS_VERSION,
    flow::MIN_OS,
    flow::MAX_OS,
    flow::CAPABILITIES,
    flow::TAG,
    FORM,
    IMAGE,
    IMAGE_TAG,
    BASELINE,
    flow::POOL,
    CREATE,
    ALLOW_DOWNLOAD,
];

/// Every option that says what the device must be.
pub const NAMES: &[&str] = &[
    "platform",
    "kind",
    "model",
    "os-version",
    "min-os",
    "max-os",
    "capabilities",
    "tag",
    "form",
    "image",
    "image-tag",
    "baseline",
    "pool",
    "require",
    "create",
    "allow-download",
];

/// The options only a hub that books by a match understands; an older one ignores or refuses them.
pub const NEW_NAMES: &[&str] = &[
    "os-version",
    "form",
    "image",
    "image-tag",
    "baseline",
    "create",
    "allow-download",
];

/// Whether `option`, a flag or one with a value, was given.
pub fn given(parsed: &Parsed, option: &str) -> bool {
    parsed.has(option) || parsed.value(option).is_some()
}

/// What the options say the device must be. `real` asks for a lab's phones and tablets.
pub fn criteria(parsed: &Parsed, real: bool) -> Result<Match, &'static str> {
    if parsed.has(ALLOW_DOWNLOAD.long) && !parsed.has(CREATE.long) {
        return Err("--allow-download is for a device a Mac makes. Give --create with it.");
    }
    let wanted = described(parsed, real);
    check(&wanted)?;
    Ok(wanted)
}

/// Check an APK request before listing devices or downloading. An omitted constraint
/// can be filled in for a match, but a different one must never be replaced.
pub(crate) fn apk_filters(platform: Option<&str>, kind: Option<&str>) -> Result<(), &'static str> {
    if platform.is_some_and(|v| !v.eq_ignore_ascii_case("android"))
        || kind.is_some_and(|v| v != "emulator")
    {
        return Err("An APK needs an Android emulator. Nothing was downloaded.");
    }
    Ok(())
}

pub(crate) fn apk_match(wanted: &mut Match) -> Result<(), &'static str> {
    apk_filters(wanted.platform.as_deref(), wanted.kind.as_deref())?;
    wanted.platform = Some("android".into());
    wanted.kind = Some("emulator".into());
    check(wanted)
}

/// A listed or reserved device, unlike a request, must actually report both fields.
pub(crate) fn apk_target(device: &Value) -> bool {
    device["kind"] == "emulator"
        && device["platform"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("android"))
}

/// Reads `wanted` as the hub does. A download that names no one system would be asked for and
/// never happen, so that is refused too.
pub fn check(wanted: &Match) -> Result<(), &'static str> {
    wanted.read()?;
    match wanted.allow_download && wanted.components().is_empty() {
        true => Err(DOWNLOAD_RULE),
        false => Ok(()),
    }
}

/// The options as a request nobody checked yet, for a command that adds to it.
pub fn described(parsed: &Parsed, real: bool) -> Match {
    let text = |name: &str| parsed.value(name).map(str::to_owned);
    let mut wanted = Match {
        platform: text("platform"),
        kind: if real {
            Some(choice::REAL_DEVICE.to_owned())
        } else {
            text("kind")
        },
        model: text("model"),
        // `borrow` has these two; here `--device` is the exact name of one listed device.
        device: None,
        os: None,
        os_version: text("os-version"),
        min_os: text("min-os"),
        max_os: text("max-os"),
        capabilities: text("capabilities"),
        form: text("form"),
        require: text("require"),
        image: text("image"),
        image_tag: text("image-tag"),
        baseline: text("baseline"),
        pool: text("pool"),
        create: parsed.has(CREATE.long),
        allow_download: parsed.has(ALLOW_DOWNLOAD.long),
    };
    if let Some(tags) = parsed.value("tag") {
        let tags = tags
            .split(',')
            .map(|tag| format!("tag={}", tag.trim()))
            .chain(wanted.require.take())
            .collect::<Vec<_>>();
        wanted.require = Some(tags.join(","));
    }
    wanted
}

/// `given`, else the baseline of [`BASELINE_VARIABLE`], checked. Only for a request that lets the
/// hub or this program choose a virtual device. Says once where one that no option gave came from.
pub fn baseline_or_default(given: Option<String>) -> Result<Option<String>, String> {
    static TOLD: std::sync::Once = std::sync::Once::new();
    if given.is_some() {
        return Ok(given);
    }
    let found = checked_default(std::env::var_os(BASELINE_VARIABLE))?;
    if let Some(baseline) = &found {
        TOLD.call_once(|| diagnostic!("Baseline {baseline} from {BASELINE_VARIABLE}."));
    }
    Ok(found)
}

fn checked_default(value: Option<std::ffi::OsString>) -> Result<Option<String>, String> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    value
        .into_string()
        .ok()
        .filter(|value| report::valid_wanted(value))
        .map(Some)
        .ok_or_else(|| format!("{BASELINE_VARIABLE}: {BASELINE_RULE}"))
}

/// Puts the baseline of [`BASELINE_VARIABLE`] into `wanted`, unless it says one, or means a device
/// that starts from none: a real one, and one that is made for the booking.
pub fn with_default_baseline(mut wanted: Match) -> Result<Match, String> {
    if !wanted.create && wanted.kind.as_deref() != Some(choice::REAL_DEVICE) {
        wanted.baseline = baseline_or_default(wanted.baseline)?;
    }
    Ok(wanted)
}

/// Whether `--retention none` was given, the only retention a command can ask for.
pub fn keeps_nothing(parsed: &Parsed) -> Result<bool, &'static str> {
    match parsed.value(RETENTION.long) {
        None => Ok(false),
        Some(choice::KEEP_NOTHING) => Ok(true),
        Some(_) => Err("--retention takes none. Leave it out for the usual rules."),
    }
}

/// The tier of `--service-tier` with the features of the options named `keep` and `except`.
pub fn tier(parsed: &Parsed, keep: &str, except: &str) -> Result<Option<ServiceTier>, String> {
    let list = |option: &str| {
        parsed
            .value(option)
            .map(|text| ServiceTier::parse_keep(text, &format!("--{option}")))
            .transpose()
    };
    let (kept, left_out) = (list(keep)?, list(except)?);
    let Some(name) = parsed.value("service-tier") else {
        return match kept.is_some() || left_out.is_some() {
            true => Err(format!("--{keep} and --{except} need --service-tier")),
            false => Ok(None),
        };
    };
    if name == "stock" && (kept.is_some() || left_out.is_some()) {
        return Err(format!(
            "--{keep} and --{except} need --service-tier lean or slim"
        ));
    }
    let tier = match (kept, left_out) {
        (Some(_), Some(_)) => return Err(format!("Use --{keep} or --{except}, not both")),
        (kept, None) => ServiceTier::new(name, kept.unwrap_or_default()),
        (None, Some(left_out)) => ServiceTier::without(name, left_out),
    };
    Ok(Some(tier?))
}

/// `tier` as a booking takes it: with one list, or none.
pub fn asked_tier(tier: &ServiceTier) -> Value {
    let mut value = json!(tier);
    if let Some(fields) = value.as_object_mut() {
        if tier.has_except() {
            fields.remove("keep");
        } else if tier.is_plain() {
            fields.retain(|name, _| name == "name");
        }
    }
    value
}

/// The tier of a booking, as a caller asked for it or as a receipt repeats it.
pub fn read_tier(value: &Value) -> Option<ServiceTier> {
    ServiceTier::asked(value)
        .or_else(|_| ServiceTier::parse(value))
        .ok()
}

/// The devices of `--candidates ID:REVISION,...`.
pub fn candidates(text: &str) -> Result<Vec<Candidate>, &'static str> {
    const RULE: &str = "Give --candidates 1 to 15 different devices as SESSION:REVISION, separated by commas, from devices list.";
    let list = text
        .split(',')
        .map(|pair| {
            let (session, revision) = pair.trim().split_once(':')?;
            Some(Candidate {
                session_id: session.to_owned(),
                revision: revision.to_owned(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(RULE)?;
    choice::valid_candidates(&list).then_some(list).ok_or(RULE)
}

/// The pairs of `--booking-meta`, checked.
pub fn booking_meta(parsed: &Parsed) -> Result<BTreeMap<String, String>, &'static str> {
    let mut meta = BTreeMap::new();
    for pair in parsed.values(BOOKING_META.long) {
        let (key, value) = pair
            .split_once('=')
            .ok_or("Give --booking-meta as key=value.")?;
        if meta.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err("Give each --booking-meta key once.");
        }
    }
    choice::valid_meta(&meta)
        .then_some(meta)
        .ok_or(choice::META_RULE)
}

/// Whether the hub lists `feature` in what it says about a token. A hub from before that says
/// nothing has no such feature; any other fault is the caller's to report.
pub fn offers(client: &HttpClient, feature: &str) -> Result<bool, Problem> {
    match crate::library::token_status(client) {
        Ok(status) => Ok(names(&status, feature)),
        Err(problem) if problem.is(Code::HubTooOld) => Ok(false),
        Err(problem) => Err(problem),
    }
}

/// The option and the field of a request that the hub of `status` does not know yet, though it
/// books by a match.
pub fn unknown_to(status: &Value, wanted: &Value) -> Option<(&'static str, &'static str)> {
    [
        (IMAGE_TAG.long, "imageTag", BY_IMAGE_TAG),
        (CREATE.long, "create", CREATES),
        (ALLOW_DOWNLOAD.long, "allowDownload", DOWNLOADS),
        ("device", "device", BORROWS),
        ("os", "os", BORROWS),
    ]
    .into_iter()
    .find(|(_, field, feature)| wanted.get(field).is_some() && !names(status, feature))
    .map(|(option, field, _)| (option, field))
}

/// Whether a token's report lists `feature`.
pub fn names(status: &Value, feature: &str) -> bool {
    status["hub"]["features"]
        .as_array()
        .is_some_and(|all| all.iter().any(|one| one == feature))
}

/// The longest booking a token's report allows on every Mac it may use, if it says so.
pub fn ceiling(status: &Value) -> Option<u64> {
    status["pools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pool| &pool["maxLeaseSeconds"])
        .chain([&status["limits"]["leaseMax"]])
        .filter_map(Value::as_u64)
        .min()
}

/// The refusal of a hub that lacks what a command needs. Nothing was asked of it.
pub fn too_old(what: &str) -> Problem {
    Problem::new(
        Code::HubTooOld,
        format!("This hub does not know {what} yet. Update the hub, or leave it out."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Parsed {
        const MORE: &[Opt] = &[
            Opt::value("platform", "p", ""),
            Opt::value("kind", "k", ""),
            Opt::value("require", "r", ""),
            Opt::value("service-tier", "t", ""),
            Opt::value("keep", "f", ""),
            Opt::value("except", "f", ""),
            BOOKING_META,
        ];
        let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        crate::spec::parse(&args, &OPTIONS.iter().chain(MORE).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn the_only_retention_is_none() {
        let read = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            keeps_nothing(&crate::spec::parse(&args, &[&RETENTION]).unwrap())
        };
        assert_eq!(read(&[]), Ok(false));
        assert_eq!(read(&["--retention", "none"]), Ok(true));
        assert!(read(&["--retention", "kept"]).is_err());
    }

    #[test]
    fn booking_meta_takes_short_pairs_once() {
        let meta = booking_meta(&parse(&[
            "--booking-meta",
            "ticket=QA-1",
            "--booking-meta",
            "note=a=b c",
        ]))
        .unwrap();
        assert_eq!(meta["ticket"], "QA-1");
        assert_eq!(meta["note"], "a=b c");
        assert!(booking_meta(&parse(&[])).unwrap().is_empty());
        let long = format!("k={}", "v".repeat(81));
        for pair in ["ticket", "two words=1", "=1", "k=", "k=a\nb", long.as_str()] {
            assert!(
                booking_meta(&parse(&["--booking-meta", pair])).is_err(),
                "{pair:?}"
            );
        }
        let many = (0..9).map(|n| format!("k{n}=v")).collect::<Vec<_>>();
        let words = many
            .iter()
            .flat_map(|pair| ["--booking-meta", pair.as_str()])
            .collect::<Vec<_>>();
        assert_eq!(booking_meta(&parse(&words)), Err(choice::META_RULE));
        let twice = ["--booking-meta", "a=1", "--booking-meta", "a=2"];
        assert!(booking_meta(&parse(&twice)).is_err());
    }

    #[test]
    fn options_become_one_request_and_tags_join_the_requirements() {
        let words = [
            "--platform",
            "ios",
            "--os-version",
            "26.0",
            "--tag",
            "ci, gpu",
            "--require",
            "gpu=metal",
            "--pool",
            "mobile",
        ];
        assert_eq!(
            json!(criteria(&parse(&words), false).unwrap()),
            json!({"platform":"ios","osVersion":"26.0","pool":"mobile",
                "require":"tag=ci,tag=gpu,gpu=metal"})
        );
        // Only the caller's word for it asks for a real phone.
        assert_eq!(json!(criteria(&parse(&[]), false).unwrap()), json!({}));
        assert_eq!(
            json!(criteria(&parse(&[]), true).unwrap()),
            json!({"kind":"device"})
        );
        for bad in [
            &["--os-version", "26", "--min-os", "25"][..],
            &["--platform", "windows"],
            &["--baseline", "../x"],
            &["--create", "--baseline", "phone"],
            &["--create", "--kind", "device"],
            &["--allow-download", "--os-version", "27.1"],
            &["--allow-download", "--create", "--min-os", "27.1"],
            &["--allow-download", "--create"],
            &["--tag", ""],
        ] {
            assert!(criteria(&parse(bad), false).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_variable_is_read_as_the_option_and_named_when_it_is_wrong() {
        let read = |value: &str| checked_default(Some(value.into()));
        assert_eq!(checked_default(None), Ok(None));
        assert_eq!(read(""), Ok(None));
        assert_eq!(read("shop"), Ok(Some("shop".into())));
        assert_eq!(read("shop@2"), Ok(Some("shop@2".into())));
        for bad in ["Shop", "shop@", "../x", " shop"] {
            assert!(
                read(bad).unwrap_err().starts_with(BASELINE_VARIABLE),
                "{bad}"
            );
        }
        // What an option says wins, whatever the variable holds.
        assert_eq!(
            baseline_or_default(Some("phone@1".into())),
            Ok(Some("phone@1".into()))
        );
    }

    #[test]
    fn every_option_of_a_match_is_named_once() {
        for option in OPTIONS {
            assert!(NAMES.contains(&option.long), "{}", option.long);
        }
        assert!(NEW_NAMES.iter().all(|name| NAMES.contains(name)));
        assert_eq!(NAMES.len(), OPTIONS.len() + 3);
    }

    #[test]
    fn a_field_an_older_hub_does_not_know_is_named() {
        let wanted = json!(criteria(&parse(&["--image-tag", "google_apis"]), false).unwrap());
        let hub = |features: &[&str]| json!({"hub": {"features": features}});
        assert_eq!(
            unknown_to(&hub(&[BY_MATCH]), &wanted),
            Some(("image-tag", "imageTag"))
        );
        assert_eq!(unknown_to(&hub(&[BY_MATCH, BY_IMAGE_TAG]), &wanted), None);
        assert_eq!(
            unknown_to(&hub(&[BY_MATCH]), &json!({"form": "phone"})),
            None
        );
        let made = json!(criteria(&parse(&["--create"]), false).unwrap());
        assert_eq!(made, json!({"create": true}));
        assert_eq!(
            unknown_to(&hub(&[BY_MATCH, BY_IMAGE_TAG]), &made),
            Some(("create", "create"))
        );
        assert_eq!(unknown_to(&hub(&[BY_MATCH, CREATES]), &made), None);
        let words = ["--create", "--allow-download", "--os-version", "27.1"];
        let loaded = json!(criteria(&parse(&words), false).unwrap());
        assert_eq!(
            loaded,
            json!({"create": true, "allowDownload": true, "osVersion": "27.1"})
        );
        assert_eq!(
            unknown_to(&hub(&[BY_MATCH, CREATES]), &loaded),
            Some(("allow-download", "allowDownload"))
        );
        assert_eq!(
            unknown_to(&hub(&[BY_MATCH, CREATES, DOWNLOADS]), &loaded),
            None
        );
    }

    #[test]
    fn a_tier_takes_one_list_and_is_sent_as_the_hub_reads_it() {
        let read = |words: &[&str]| tier(&parse(words), "keep", "except");
        let sent = |words: &[&str]| asked_tier(&read(words).unwrap().unwrap());
        assert_eq!(read(&[]), Ok(None));
        assert_eq!(sent(&["--service-tier", "lean"]), json!({"name":"lean"}));
        assert_eq!(
            sent(&["--service-tier", "lean", "--keep", "push,photos"]),
            json!({"name":"lean","keep":["photos","push"]})
        );
        assert_eq!(
            sent(&["--service-tier", "slim", "--except", "push"]),
            json!({"name":"slim","except":["push"]})
        );
        for bad in [
            &["--keep", "push"][..],
            &["--service-tier", "stock", "--except", "push"],
            &[
                "--service-tier",
                "lean",
                "--keep",
                "push",
                "--except",
                "photos",
            ],
            &["--service-tier", "lean", "--keep", "nothing"],
            &["--service-tier", "other"],
        ] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
        // What a command sends, the hub accepts.
        for words in [
            &["--service-tier", "lean", "--keep", "push"][..],
            &["--service-tier", "lean", "--except", "push"],
            &["--service-tier", "stock"],
        ] {
            assert_eq!(
                ServiceTier::asked(&sent(words)).unwrap(),
                read(words).unwrap().unwrap()
            );
        }
    }

    #[test]
    fn candidates_are_pairs_of_a_session_and_its_revision() {
        let (a, b, r) = ("a".repeat(43), "b".repeat(43), "r".repeat(43));
        let two = candidates(&format!("{a}:{r}, {b}:{r}")).unwrap();
        assert_eq!((two.len(), two[1].session_id.as_str()), (2, b.as_str()));
        for bad in [
            String::new(),
            a.clone(),
            format!("{a}:{r},{a}:{r}"),
            format!("{a}:short"),
        ] {
            assert!(candidates(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_ceiling_is_the_shortest_a_token_may_meet() {
        let status = json!({"limits":{"leaseMax":3600},"pools":[
            {"host":"Studio","maxLeaseSeconds":null},{"host":"Mini","maxLeaseSeconds":900}]});
        assert_eq!(ceiling(&status), Some(900));
        assert_eq!(
            ceiling(&json!({"limits":{"leaseMax":3600},"pools":null})),
            Some(3600)
        );
        assert_eq!(ceiling(&json!({})), None);
        assert!(names(
            &json!({"hub":{"features":["booking-match"]}}),
            BY_MATCH
        ));
        assert!(!names(&json!({"hub":{}}), BY_MATCH));
    }
}
