//! `tether lab enroll`, `tag` and `unenroll`: the only ways into and out of the enrollment file.
//! No agent tool, hub message or browser action reaches these functions.
//!
//! Enrolling checks the phone first and writes nothing when a check fails; each refusal has a
//! code (for `--json` and scripts) and one sentence that says what to do.

use std::io;
use std::path::Path;

use super::store::{Claims, LabFile, LabStore, Phone, new_alias};
use super::store::{Hold, Phase};
use super::{Attached, Condition, Connection, LabPlatform, PhoneProbe, supported_os};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotFound,
    Untrusted,
    Locked,
    DeveloperModeOff,
    DebuggingNotAllowed,
    Virtual,
    /// The same phone (by hardware ID) is enrolled under another ID.
    SamePhone,
    UnsupportedOs,
    /// Another state folder of this Mac enrolled it.
    OtherStateFolder,
    /// A phone on the network needs `--allow-network`.
    NetworkNeedsOptIn,
    /// The phone does not give its hardware ID, so it could not be told from another one later.
    NoHardwareId,
    NotConfirmed,
    StateUnknown,
    Full,
    NotEnrolled,
    ProbeFailed,
    /// The phone's apps could not be read, or one has an ID Tether could not remove it by.
    AppsUnreadable,
    /// The serial number is one that many phones share.
    SharedSerial,
    /// The phone has a second user or a work profile.
    OtherUsers,
    /// A hold or a cleanup runs on the phone now.
    Busy,
    /// More apps than an enrollment keeps.
    TooManyApps,
    /// Enrolled again with apps the earlier list did not have, or that were uninstalled and
    /// installed again since: the operator says what happens to them (`--keep-new-apps` or
    /// `--remove-new-apps`).
    NewApps(Vec<String>),
    Storage(String),
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Untrusted => "not_trusted",
            Self::Locked => "locked",
            Self::DeveloperModeOff => "developer_mode_off",
            Self::DebuggingNotAllowed => "usb_debugging_not_allowed",
            Self::Virtual => "virtual_device",
            Self::SamePhone => "same_phone_other_id",
            Self::UnsupportedOs => "unsupported_os",
            Self::OtherStateFolder => "enrolled_elsewhere",
            Self::NetworkNeedsOptIn => "network_needs_allow_network",
            Self::NoHardwareId => "no_hardware_id",
            Self::NotConfirmed => "not_confirmed",
            Self::StateUnknown => "state_unknown",
            Self::Full => "too_many_phones",
            Self::NotEnrolled => "not_enrolled",
            Self::ProbeFailed => "cannot_list_phones",
            Self::AppsUnreadable => "apps_unreadable",
            Self::SharedSerial => "shared_serial",
            Self::OtherUsers => "other_users",
            Self::Busy => "busy",
            Self::TooManyApps => "too_many_apps",
            Self::NewApps(_) => "new_apps",
            Self::Storage(_) => "storage",
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::NotFound => {
                "No phone with that ID is plugged into this Mac. `tether lab attached` lists the ones that are."
            }
            Self::Untrusted => {
                "The phone does not trust this Mac yet: unlock it, tap Trust and try again."
            }
            Self::Locked => "The phone is locked: unlock it and try again.",
            Self::DeveloperModeOff => {
                "Developer Mode is off: turn it on in Settings › Privacy & Security › Developer Mode, restart the phone and try again."
            }
            Self::DebuggingNotAllowed => {
                "USB debugging is not allowed for this Mac: turn on USB debugging, accept this Mac on the phone and try again."
            }
            Self::Virtual => "That is a simulator or emulator. Only real phones are enrolled.",
            Self::SamePhone => {
                "This phone is already enrolled under another ID. Unenroll that one first."
            }
            Self::UnsupportedOs => {
                "The phone's system is too old for a lab: it needs iOS 17 or Android 10 or later."
            }
            Self::OtherStateFolder => {
                "Another Tether state folder on this Mac has enrolled this phone. Unenroll it there first."
            }
            Self::NetworkNeedsOptIn => {
                "This phone is reached over the network. Plug it in, or enroll it with --allow-network if it is a test phone nobody else uses."
            }
            Self::NoHardwareId => {
                "The phone does not give its hardware ID over the network, so another phone at the same address could pass for it. Plug it in with a cable."
            }
            Self::NotConfirmed => {
                "Not enrolled: the last four characters did not match. Run the command again, or give the full ID with --yes."
            }
            Self::StateUnknown => {
                "Tether could not confirm one unlocked phone with this ID. Connect only the intended phone, unlock it and try again."
            }
            Self::Full => "This Mac has the most lab phones it can keep. Unenroll one first.",
            Self::NotEnrolled => "No enrolled phone has that ID. `tether lab list` shows them.",
            Self::ProbeFailed => {
                "Tether could not list the phones plugged into this Mac. Check that Xcode's devicectl or Android's adb works here."
            }
            Self::AppsUnreadable => {
                "Tether could not read every app on the phone, so it could not clean the phone after a hold. Check the device tools and app IDs, then try again."
            }
            Self::SharedSerial => {
                "The phone's serial number is a placeholder that other phones have too, so Tether could not tell it from them. It cannot be a lab phone."
            }
            Self::OtherUsers => {
                "The phone has a second user or a work profile, whose apps Tether does not clean. Remove it on the phone and try again."
            }
            Self::Busy => {
                "The phone is held or being cleaned now. Try again when `tether lab list` shows it ready."
            }
            Self::TooManyApps => {
                "The phone has more than 2000 apps Tether could remove, more than a lab phone keeps. Remove some and try again."
            }
            Self::NewApps(apps) if apps.is_empty() => {
                "The list of new apps changed while you were deciding. Check the phone and enroll it again."
            }
            Self::NewApps(_) => {
                "The phone has apps that were not on it when it was enrolled before, or that were installed anew since. Enroll it again with --keep-new-apps to keep them between holds, or --remove-new-apps to have the next cleanup remove them."
            }
            Self::Storage(message) => message,
        };
        f.write_str(text)
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Storage(if error.kind() == io::ErrorKind::InvalidData {
            error.to_string()
        } else {
            "Tether could not write the lab phone list in its state folder.".into()
        })
    }
}

/// What enrolling changes after each hold, said before the operator confirms.
pub fn promise(platform: LabPlatform) -> &'static str {
    match platform {
        LabPlatform::Ios => {
            "After each hold, and before the phone is offered again after it was unplugged, locked or away, Tether removes every app developer tools installed that is not on the phone now. Apps from the App Store and TestFlight, and Tether's own test runner, are never touched, and settings, accounts and the data of the apps that stay are not put back. Fleet agents and CI that are allowed this phone can install apps, tap, type and record its screen. Enroll only a test phone nobody uses for anything else."
        }
        LabPlatform::Android => {
            "After each hold, and before the phone is offered again after it was unplugged, locked or away, Tether removes every app a user installed that is not on the phone now. Settings, accounts and the data of the apps that stay are not put back. Fleet agents and CI that are allowed this phone can install apps, clear their data, tap, type and record its screen. Enroll only a test phone nobody uses for anything else."
        }
    }
}

/// Whether `answer` confirms enrolling `id`: its last four characters, ignoring case.
pub fn confirms(id: &str, answer: &str) -> bool {
    let tail: String = id
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    !tail.is_empty() && answer.trim().eq_ignore_ascii_case(&tail)
}

pub struct Request<'a> {
    /// The exact ID, as `tether lab attached` lists it. Names are never accepted.
    pub id: &'a str,
    /// `--tags`: None keeps the tags of a phone enrolled before.
    pub tags: Option<Vec<String>>,
    pub allow_network: bool,
    pub automatic: bool,
    /// What happens to apps the phone has now that the earlier enrollment did not list: None
    /// refuses with [`Refusal::NewApps`], `Some(true)` keeps them between holds, `Some(false)`
    /// keeps the earlier list, so the next cleanup removes them.
    pub keep_new_apps: Option<bool>,
}

/// What [`enroll`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enrolled {
    pub phone: Phone,
    /// Apps not on the earlier list that are kept now (`--keep-new-apps`) or that the next
    /// cleanup removes (`--remove-new-apps`).
    pub new_apps: Vec<String>,
    /// A different phone was enrolled under this ID before, and its cleanup had not finished:
    /// whatever its last holder installed may still be on that phone.
    pub replaced_unfinished: bool,
}

/// What [`unenroll`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unenrolled {
    pub phone: Phone,
    /// The phone's last hold or cleanup had not finished: apps its last holder installed may
    /// still be on it.
    pub unfinished: bool,
}

/// Whether a host runs a hold or a cleanup on the phone `alias` now. A marker left by a host
/// that stopped does not count: the next host cleans the phone anyway.
fn busy(store: &LabStore, file: &LabFile, alias: &str) -> bool {
    file.holds.get(alias).is_some_and(|hold| hold.busy()) && super::store::host_running(store.dir())
}

/// The phone with `id`, after the checks enrollment makes; nothing is written yet.
pub async fn check(
    store: &LabStore,
    claims: Option<&Claims>,
    probe: &dyn PhoneProbe,
    request: &Request<'_>,
) -> Result<Attached, Refusal> {
    let sighting = probe
        .attached(super::Scope::Id(request.id))
        .await
        .map_err(|_| Refusal::ProbeFailed)?;
    let mut matching = sighting
        .phones
        .into_iter()
        .filter(|phone| phone.id == request.id);
    let phone = matching.next().ok_or(Refusal::NotFound)?;
    if matching.next().is_some() {
        return Err(Refusal::StateUnknown);
    }
    if phone.virtual_device {
        return Err(Refusal::Virtual);
    }
    match phone.condition {
        Condition::Ready => {}
        Condition::Untrusted => return Err(Refusal::Untrusted),
        Condition::Locked => return Err(Refusal::Locked),
        Condition::DeveloperModeOff => return Err(Refusal::DeveloperModeOff),
        Condition::DebuggingNotAllowed => return Err(Refusal::DebuggingNotAllowed),
        Condition::Unknown => return Err(Refusal::StateUnknown),
    }
    if phone.connection == Connection::Network && (!request.allow_network || request.automatic) {
        return Err(Refusal::NetworkNeedsOptIn);
    }
    let hardware = phone.hardware.as_deref().ok_or(Refusal::NoHardwareId)?;
    if phone.platform == LabPlatform::Android && placeholder_serial(hardware) {
        return Err(Refusal::SharedSerial);
    }
    if !supported_os(phone.platform, &phone.os) {
        return Err(Refusal::UnsupportedOs);
    }
    let file = store.read()?;
    // The same phone by cable and over the network, or after its ID changed.
    if file
        .by_hardware(hardware)
        .is_some_and(|known| known.id != phone.id)
    {
        return Err(Refusal::SamePhone);
    }
    if let Some(claims) = claims
        && claims.other_folder(hardware, store.dir()).is_some()
    {
        return Err(Refusal::OtherStateFolder);
    }
    Ok(phone)
}

/// Serial numbers that makers leave in place of a real one, so that many phones share them.
fn placeholder_serial(serial: &str) -> bool {
    const KNOWN: [&str; 7] = [
        "unknown",
        "null",
        "none",
        "0123456789",
        "1234567890",
        "0123456789ABCDEF",
        "1234567890ABCDEF",
    ];
    KNOWN.iter().any(|known| known.eq_ignore_ascii_case(serial))
        || serial
            .bytes()
            .all(|byte| Some(byte) == serial.bytes().next())
}

/// Enrolls `phone` (from [`check`]), or refreshes its model, OS and apps when it is enrolled
/// already, keeping its alias and, unless `tags` says otherwise, its tags. A refresh also ends a
/// cleanup that stopped for good: the operator has looked at the phone. Apps the earlier list
/// did not have are kept or left for the cleanup only as `keep_new_apps` says.
pub async fn enroll(
    store: &LabStore,
    claims: Option<&Claims>,
    probe: &dyn PhoneProbe,
    request: &Request<'_>,
    phone: &Attached,
    now: i64,
) -> Result<Enrolled, Refusal> {
    enroll_with_review(store, claims, probe, request, phone, None, now).await
}

/// An interactive keep or remove decision covers only the new app IDs shown to the
/// operator. An explicit command-line flag applies to the current list.
pub async fn enroll_with_review(
    store: &LabStore,
    claims: Option<&Claims>,
    probe: &dyn PhoneProbe,
    request: &Request<'_>,
    phone: &Attached,
    reviewed: Option<&[String]>,
    now: i64,
) -> Result<Enrolled, Refusal> {
    // The operator can spend time confirming a phone or deciding about new apps.
    // Recheck before reading its apps, and after the inventory on either path.
    let recheck = async || {
        let seen = check(store, claims, probe, request).await?;
        if seen.id != phone.id || seen.platform != phone.platform || seen.hardware != phone.hardware
        {
            return Err(Refusal::StateUnknown);
        }
        Ok(seen)
    };
    if !request.automatic {
        recheck().await?;
    }
    let unreadable = |_| Refusal::AppsUnreadable;
    let mut apps = probe.apps(phone).await.map_err(unreadable)?;
    let runner = super::runner_id(store.dir());
    apps.retain(|app| !super::is_tether_runner(phone.platform, app, &runner));
    apps.sort();
    apps.dedup();
    if apps.len() > super::store::MAX_APPS {
        return Err(Refusal::TooManyApps);
    }
    let marks = probe.marks(phone).await.map_err(unreadable)?;
    if marks.other_users {
        return Err(Refusal::OtherUsers);
    }
    if phone.platform == LabPlatform::Android
        && !apps.iter().all(|app| marks.installed_at.contains_key(app))
    {
        return Err(Refusal::AppsUnreadable);
    }
    let phone = recheck().await?;
    let hardware = phone.hardware.clone().ok_or(Refusal::NoHardwareId)?;
    let enrolled = store.update(|file: &mut LabFile| {
        if file
            .by_hardware(&hardware)
            .is_some_and(|known| known.id != phone.id)
        {
            return Err(Refusal::SamePhone);
        }
        let previous = file.phones.iter().position(|known| known.id == phone.id);
        // Reading the apps took a while: someone may have enrolled the phone by hand meanwhile,
        // or unenrolled it.
        if request.automatic {
            if previous.is_some() || file.by_hardware(&hardware).is_some() {
                return Err(Refusal::SamePhone);
            }
            if file.unenrolled.contains(&hardware) {
                return Err(Refusal::NotEnrolled);
            }
        }
        if previous.is_none() && file.phones.len() >= super::store::MAX_PHONES {
            return Err(Refusal::Full);
        }
        if let Some(index) = previous
            && busy(store, file, &file.phones[index].alias)
        {
            return Err(Refusal::Busy);
        }
        let earlier = previous.map(|index| file.phones.remove(index));
        // A different phone under a known ID is a new enrollment, with a new alias. The marker
        // of the phone it replaces goes with it.
        let (earlier, replaced) = match earlier {
            Some(known) if known.hardware == hardware => (Some(known), None),
            other => (None, other),
        };
        let replaced_unfinished = replaced
            .as_ref()
            .is_some_and(|known| file.holds.remove(&known.alias).is_some());
        let new_apps: Vec<String> = earlier.as_ref().map_or_else(Vec::new, |known| {
            let previous_apps = phone.platform.app_keys(&known.apps);
            apps.iter()
                .filter(|app| {
                    !previous_apps.contains(phone.platform.app_key(app).as_ref())
                        || known.installed_at.get(*app) != marks.installed_at.get(*app)
                })
                .cloned()
                .collect()
        });
        if let Some(shown) = reviewed
            && phone.platform.app_keys(shown) != phone.platform.app_keys(&new_apps)
        {
            return Err(Refusal::NewApps(new_apps));
        }
        let kept: Vec<String> = match (new_apps.is_empty(), request.keep_new_apps) {
            (true, _) | (false, Some(true)) => apps.clone(),
            (false, None) => return Err(Refusal::NewApps(new_apps)),
            (false, Some(false)) => apps
                .iter()
                .filter(|app| !new_apps.contains(app))
                .cloned()
                .collect(),
        };
        let record = Phone {
            id: phone.id.clone(),
            alias: earlier
                .as_ref()
                .map_or_else(|| new_alias(phone.platform), |known| known.alias.clone()),
            platform: phone.platform,
            hardware: hardware.clone(),
            address: phone.address.clone(),
            model: phone.model.clone(),
            os: phone.os.clone(),
            form: phone.form,
            tags: request
                .tags
                .clone()
                .or_else(|| earlier.as_ref().map(|known| known.tags.clone()))
                .unwrap_or_default(),
            // Each enrollment says again whether the network is allowed.
            network: request.allow_network && !request.automatic,
            installed_at: marks
                .installed_at
                .iter()
                .filter(|(app, _)| kept.contains(app))
                .map(|(app, at)| (app.clone(), *at))
                .collect(),
            wireless_debugging: marks.wireless_debugging,
            apps: kept,
            automatic: request.automatic,
            enrolled_at: earlier.as_ref().map_or(now, |known| known.enrolled_at),
            checked_at: now,
        };
        file.holds.remove(&record.alias);
        if !new_apps.is_empty() && request.keep_new_apps == Some(false) {
            // The cleanup removes them before the phone is offered.
            let mut marker = Hold::new(Phase::Cleaning, "", now);
            marker.reason = Some("enrolled_again".into());
            file.holds.insert(record.alias.clone(), marker);
        }
        file.unenrolled.retain(|known| *known != hardware);
        file.phones.push(record.clone());
        Ok(Enrolled {
            phone: record,
            new_apps,
            replaced_unfinished,
        })
    })?;
    if let Some(claims) = claims {
        let _ = claims.claim(&hardware, store.dir());
    }
    Ok(enrolled)
}

/// Whether `tether control on` set up control of this iPhone or iPad in the state folder
/// (`DeviceControl.json`, by hardware UDID). Without it agents get the phone's picture only.
/// None for Android phones, which need nothing set up.
pub fn control_set_up(state_dir: &Path, phone: &Phone) -> Option<bool> {
    if phone.platform != LabPlatform::Ios {
        return None;
    }
    let text = std::fs::read_to_string(state_dir.join("DeviceControl.json")).ok();
    let choices: Option<serde_json::Value> = text.and_then(|text| serde_json::from_str(&text).ok());
    Some(choices.is_some_and(|choices| {
        choices["devices"]
            .as_object()
            .is_some_and(|devices| devices.contains_key(&phone.hardware.to_uppercase()))
    }))
}

/// `tether lab tag <id> [a,b]`: replaces the phone's tags. Returns the phone and whether it is
/// held now: the hub sees the new tags only when that hold ends, so a running job keeps the
/// phone it was given.
pub fn tag(store: &LabStore, id: &str, tags: Vec<String>) -> Result<(Phone, bool), Refusal> {
    store.update(|file: &mut LabFile| {
        let index = file
            .phones
            .iter()
            .position(|phone| phone.id == id || phone.alias == id)
            .ok_or(Refusal::NotEnrolled)?;
        let held = file
            .holds
            .get(&file.phones[index].alias)
            .is_some_and(|hold| hold.phase == Phase::Held);
        let phone = &mut file.phones[index];
        phone.tags = tags;
        Ok((phone.clone(), held))
    })
}

/// `tether lab unenroll <id>`: the phone is no longer offered and no longer cleaned. Refused
/// only while a host holds the phone or cleans it now, so that a running cleanup never loses
/// its marker; an absent or blocked phone can always be unenrolled, with a warning that its
/// last holder's apps may remain. The phone is remembered as unenrolled by hand, so that
/// automatic enrollment leaves it alone.
pub fn unenroll(
    store: &LabStore,
    claims: Option<&Claims>,
    id: &str,
) -> Result<Unenrolled, Refusal> {
    let removed = store.update(|file: &mut LabFile| {
        let index = file
            .phones
            .iter()
            .position(|phone| phone.id == id || phone.alias == id)
            .ok_or(Refusal::NotEnrolled)?;
        if busy(store, file, &file.phones[index].alias) {
            return Err(Refusal::Busy);
        }
        let phone = file.phones.remove(index);
        let unfinished = file.holds.remove(&phone.alias).is_some();
        file.remember_unenrolled(&phone.hardware);
        Ok(Unenrolled { phone, unfinished })
    })?;
    if let Some(claims) = claims {
        claims.release(&removed.phone.hardware, store.dir());
    }
    Ok(removed)
}

/// The phones `--auto-enroll` may enroll now: plugged in by cable, ready, not enrolled, and not
/// unenrolled by hand.
pub fn automatic_candidates<'a>(file: &LabFile, attached: &'a [Attached]) -> Vec<&'a Attached> {
    attached
        .iter()
        .filter(|phone| {
            phone.connection == Connection::Usb
                && !phone.virtual_device
                && phone.condition == Condition::Ready
                && file.phone(&phone.id).is_none()
                && phone.hardware.as_deref().is_some_and(|hardware| {
                    file.by_hardware(hardware).is_none()
                        && !file.unenrolled.iter().any(|known| known == hardware)
                })
        })
        .collect()
}

/// The state folder the standalone host uses when `tether serve` is given none.
pub fn default_state_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join("Library/Application Support/Tether/standalone"))
}
