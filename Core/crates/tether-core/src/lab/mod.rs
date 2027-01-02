//! Lab phones: real iPhones, iPads and Android phones that the operator of a dedicated Mac has
//! enrolled as test phones, so that fleet agents and CI may hold them.
//!
//! - [`store`]: the private enrollment file in the host's state folder, with the marker of each
//!   hold, written before the hold starts.
//! - [`enroll`]: what `tether lab enroll` checks before it writes anything, and its refusals.
//! - [`probe`]: what this Mac can see of the phones plugged into it ([`PhoneProbe`]), and the
//!   readers of `devicectl` and `adb` output behind the real one.
//! - [`hold`]: the phones offered to a fleet ([`LabHost`]): their states, the one check every
//!   agent call on a real device passes ([`HeldPhones`]), and the cleanup after each hold.
//!
//! A phone nobody enrolled is never listed to agents, never held and never changed: everything
//! here starts from the enrollment file, and nothing an agent or a hub sends can write to it.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub mod enroll;
pub mod fixture;
pub mod hold;
pub mod probe;
pub mod store;

pub use hold::{AppRefusal, HeldPhones, LabEvent, LabHost, Offered, PhoneState, SessionsGate};
pub use store::{LabStore, Phone};

/// The phone platforms a lab can hold. iPadOS counts as iOS here; the form tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabPlatform {
    Ios,
    Android,
}

impl LabPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }

    /// Compare iOS bundle IDs without case. Keep the spelling the phone gave for actual commands.
    fn app_key(self, id: &str) -> Cow<'_, str> {
        match self {
            Self::Ios => Cow::Owned(id.to_ascii_lowercase()),
            Self::Android => Cow::Borrowed(id),
        }
    }

    fn app_keys(self, apps: &[String]) -> HashSet<Cow<'_, str>> {
        apps.iter().map(|app| self.app_key(app)).collect()
    }

    /// The platform as the hub and the device lists name it.
    pub fn summary_name(self, form: Form) -> &'static str {
        match (self, form) {
            (Self::Ios, Form::Tablet) => "iPadOS",
            (Self::Ios, Form::Phone) => "iOS",
            (Self::Android, _) => "android",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Form {
    Phone,
    Tablet,
}

impl Form {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Tablet => "tablet",
        }
    }
}

/// How the phone reaches this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Connection {
    Usb,
    Network,
}

/// Whether a phone that is plugged in can be used now, as far as this Mac can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Ready,
    /// Not paired with this Mac (iOS), or this Mac's key not accepted (Android).
    Untrusted,
    Locked,
    DeveloperModeOff,
    /// Android: USB debugging is off or this Mac is not allowed yet.
    DebuggingNotAllowed,
    /// The phone answers but its state is unknown, such as while it starts.
    Unknown,
}

/// A phone this Mac sees now. Only [`PhoneProbe`] makes these; tests use fakes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    /// The ID Tether's tools use for it: CoreDevice's identifier, or the `adb` serial.
    pub id: String,
    pub platform: LabPlatform,
    /// The hardware identity: the UDID of an iPhone, the serial number of an Android phone.
    /// None when the phone does not say (an untrusted one, say).
    #[serde(default)]
    pub hardware: Option<String>,
    /// The network address of a phone that is reached over the network.
    #[serde(default)]
    pub address: Option<String>,
    pub connection: Connection,
    pub model: String,
    pub os: String,
    /// Android: the ABIs the phone runs, its own first.
    #[serde(default)]
    pub abis: Vec<String>,
    pub form: Form,
    pub condition: Condition,
    /// A simulator or emulator that a tool lists among real devices.
    #[serde(default)]
    pub virtual_device: bool,
}

/// Which phones one look asks about. The listing itself names every phone plugged in, but only
/// the phones in scope are asked anything more (their lock state, their properties) or returned.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    /// Every phone: `tether lab attached` and `--auto-enroll`.
    All,
    /// The one phone with this ID, whatever its platform: enrollment.
    Id(&'a str),
    /// Only these enrolled phones, by platform and the ID the tools use: a host's checks. The
    /// tool of a platform none of them has is not run.
    Only(&'a [(LabPlatform, String)]),
}

impl Scope<'_> {
    pub fn includes(&self, id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Id(only) => *only == id,
            Self::Only(phones) => phones.iter().any(|(_, known)| known == id),
        }
    }

    /// A CoreDevice ID and an adb serial can be the same string. The host
    /// may ask for details only on the platform the operator enrolled.
    fn includes_phone(&self, platform: LabPlatform, id: &str) -> bool {
        match self {
            Self::Only(phones) => phones
                .iter()
                .any(|(kind, known)| *kind == platform && known == id),
            _ => self.includes(id),
        }
    }

    /// Whether the look needs the tool of `platform`.
    pub fn asks(&self, platform: LabPlatform) -> bool {
        match self {
            Self::All | Self::Id(_) => true,
            Self::Only(phones) => phones.iter().any(|(known, _)| *known == platform),
        }
    }
}

/// What one look found. A platform whose tool did not answer is not in `answered`, and says
/// nothing about its phones: they are neither present nor gone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sighting {
    pub phones: Vec<Attached>,
    pub answered: Vec<LabPlatform>,
}

impl Sighting {
    pub fn answered(&self, platform: LabPlatform) -> bool {
        self.answered.contains(&platform)
    }
}

/// What tells the apps an Android phone keeps from others under the same names, and what else a
/// holder can open on the phone's own screens. Empty for an iPhone or iPad.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks {
    /// When each app was first installed, in milliseconds since 1970. An update keeps it, and
    /// Android takes an update only from the app's own signer. Whoever wants another app under
    /// the same name has to uninstall the first one, which changes it.
    #[serde(default)]
    pub installed_at: BTreeMap<String, i64>,
    /// The phone takes `adb` connections over the network.
    #[serde(default)]
    pub wireless_debugging: bool,
    /// There is a user or a work profile besides the phone's first user.
    #[serde(default)]
    pub other_users: bool,
}

/// What this Mac can see of the phones plugged into it, and the two changes a cleanup makes.
/// The real one runs `devicectl` and `adb` ([`probe::SystemProbe`]); nothing else in this
/// module talks to a phone.
#[async_trait]
pub trait PhoneProbe: Send + Sync {
    /// The phones in `scope` this Mac sees now. Fails only when no tool answered.
    async fn attached(&self, scope: Scope<'_>) -> Result<Sighting, String>;
    /// The apps a cleanup may remove: on iOS those developer tools installed and can see, on
    /// Android the ones a user installed. Bundle and package IDs only.
    /// Fails when one of them has an ID that [`uninstall`](Self::uninstall) could not take.
    async fn apps(&self, phone: &Attached) -> Result<Vec<String>, String>;
    /// See [`Marks`].
    async fn marks(&self, phone: &Attached) -> Result<Marks, String>;
    /// Recheck profiles immediately before removing an app on Android.
    async fn other_users(&self, phone: &Attached) -> Result<bool, String> {
        Ok(self.marks(phone).await?.other_users)
    }
    async fn uninstall(&self, phone: &Attached, app: &str) -> Result<(), String>;
}

/// The ID of Tether's own test runner on an iPhone or iPad, as `tether control on` installs it
/// from this state folder (`DeviceControl.json`): `<prefix>.TetherDriverUITests.xctrunner`, with
/// the prefix that was chosen or the one made from the team, as `DriverConfiguration.resolved`
/// does in Swift. A cleanup keeps this one app and no other with such a name; no holder may
/// install an app under it.
pub fn runner_id(state_dir: &Path) -> String {
    let choices: serde_json::Value = std::fs::read(state_dir.join("DeviceControl.json"))
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default();
    let chosen = |key: &str| choices[key].as_str().and_then(filled);
    runner_name(
        chosen("teamID"),
        chosen("bundlePrefix"),
        std::env::var("TETHER_BUNDLE_PREFIX").ok(),
    )
}

fn filled(text: &str) -> Option<String> {
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

fn runner_name(
    team: Option<String>,
    prefix: Option<String>,
    environment: Option<String>,
) -> String {
    const PROJECT: &str = "dev.tether.driver";
    let prefix = match (prefix, team) {
        (Some(prefix), _) => prefix,
        (None, Some(team)) => {
            let team: String = team
                .to_lowercase()
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect();
            if team.is_empty() {
                PROJECT.to_owned()
            } else {
                format!("{PROJECT}.{team}")
            }
        }
        (None, None) => environment
            .as_deref()
            .and_then(filled)
            .unwrap_or_else(|| PROJECT.to_owned()),
    };
    format!("{prefix}.TetherDriverUITests.xctrunner")
}

/// Whether `app` is that runner. Android phones have none.
pub fn is_tether_runner(platform: LabPlatform, app: &str, runner: &str) -> bool {
    platform == LabPlatform::Ios && app.eq_ignore_ascii_case(runner)
}

/// The lowest OS versions a lab phone may run: `devicectl` needs iOS 17, and Android 10 is the
/// first with the package and input commands the tools rely on.
pub fn supported_os(platform: LabPlatform, os: &str) -> bool {
    let major = os
        .split('.')
        .next()
        .and_then(|major| major.trim().parse::<u32>().ok());
    match (platform, major) {
        (LabPlatform::Ios, Some(major)) => major >= 17,
        (LabPlatform::Android, Some(major)) => major >= 10,
        _ => false,
    }
}

/// A tag names a group of lab phones in a pool file: lowercase letters, digits, `-` and `_`.
pub fn valid_tag(tag: &str) -> bool {
    (1..=32).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub const MAX_TAGS: usize = 16;

/// Splits `a,b` into checked tags, without duplicates, in the order given.
pub fn parse_tags(text: &str) -> Result<Vec<String>, String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in text.split(',').map(str::trim).filter(|tag| !tag.is_empty()) {
        if !valid_tag(tag) {
            return Err(format!(
                "\"{tag}\" is not a tag: use up to 32 lowercase letters, digits, - and _."
            ));
        }
        if !tags.iter().any(|known| known == tag) {
            tags.push(tag.to_owned());
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(format!("A phone takes at most {MAX_TAGS} tags."));
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_versions_below_the_tools_are_unsupported() {
        assert!(supported_os(LabPlatform::Ios, "17.0"));
        assert!(supported_os(LabPlatform::Ios, "27.2.1"));
        assert!(!supported_os(LabPlatform::Ios, "16.7"));
        assert!(supported_os(LabPlatform::Android, "10"));
        assert!(!supported_os(LabPlatform::Android, "9"));
        assert!(!supported_os(LabPlatform::Android, ""));
        assert!(!supported_os(LabPlatform::Ios, "beta"));
    }

    #[test]
    fn the_runner_is_the_one_this_state_folder_installs() {
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            runner_name(None, None, None),
            "dev.tether.driver.TetherDriverUITests.xctrunner"
        );
        assert_eq!(
            runner_name(some("AB12-CD"), None, some("com.example.env")),
            "dev.tether.driver.ab12cd.TetherDriverUITests.xctrunner"
        );
        assert_eq!(
            runner_name(some("AB12"), some("com.example.mine"), None),
            "com.example.mine.TetherDriverUITests.xctrunner"
        );
        assert_eq!(
            runner_name(None, None, some("com.example.env")),
            "com.example.env.TetherDriverUITests.xctrunner"
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("DeviceControl.json"),
            r#"{"devices":{},"teamID":"AB12"}"#,
        )
        .unwrap();
        let runner = runner_id(dir.path());
        assert_eq!(
            runner,
            "dev.tether.driver.ab12.TetherDriverUITests.xctrunner"
        );
        assert!(is_tether_runner(LabPlatform::Ios, &runner, &runner));
        assert!(!is_tether_runner(LabPlatform::Android, &runner, &runner));
        let other = "com.example.TetherDriverUITests.xctrunner";
        assert!(!is_tether_runner(LabPlatform::Ios, other, &runner));
    }

    #[test]
    fn tags_are_short_plain_words() {
        assert_eq!(parse_tags("ci, smoke,ci").unwrap(), ["ci", "smoke"]);
        assert_eq!(parse_tags("").unwrap(), Vec::<String>::new());
        assert!(parse_tags("Upper").is_err());
        assert!(parse_tags("a b").is_err());
        assert!(parse_tags(&"x".repeat(33)).is_err());
        let many: Vec<String> = (0..17).map(|n| format!("t{n}")).collect();
        assert!(parse_tags(&many.join(",")).is_err());
    }
}
