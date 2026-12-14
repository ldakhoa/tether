//! App actions: what a person does to a device to put the app under test into a state. A push
//! notification arrives, a permission is already granted or refused, the status bar is tidy for
//! a screenshot, the keychain is empty, the app starts in another language.
//!
//! Mirrors `TetherCore`'s `AppActions.swift`. The names (the `as_str` of every enum) are the raw
//! values of the Swift types, which is also how they cross the FFI boundary.

use serde_json::Value;

use crate::model::AppLaunchOptions;

// MARK: Push notifications

/// The most bytes a push notification payload may have.
pub const PUSH_MAXIMUM_SIZE: usize = 4096;

/// A top-level payload key that names the app the notification is for.
pub const PUSH_TARGET_BUNDLE_KEY: &str = "Simulator Target Bundle";

/// Why a push notification payload cannot be sent. The texts match `PushPayloadProblem` in
/// Swift, minus "not JSON": a tool argument is JSON already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushPayloadProblem {
    NotAnObject,
    MissingAps,
    TooLarge { bytes: usize },
}

impl PushPayloadProblem {
    pub fn describe(&self) -> String {
        match self {
            Self::NotAnObject => "must be a JSON object, starting with { and ending with }".into(),
            Self::MissingAps => "needs an \"aps\" object at the top level".into(),
            Self::TooLarge { bytes } => format!(
                "is {bytes} bytes; a push notification can carry at most {PUSH_MAXIMUM_SIZE}"
            ),
        }
    }
}

/// The payload as sent to the device (compact JSON), or what is wrong with it. The same rules as
/// `PushPayload.problem(in:)`: a JSON object with an "aps" object at the top level, at most
/// [`PUSH_MAXIMUM_SIZE`] bytes.
pub fn push_payload_bytes(payload: &Value) -> Result<Vec<u8>, PushPayloadProblem> {
    let Some(object) = payload.as_object() else {
        return Err(PushPayloadProblem::NotAnObject);
    };
    if !object.get("aps").is_some_and(Value::is_object) {
        return Err(PushPayloadProblem::MissingAps);
    }
    let bytes = serde_json::to_vec(payload).expect("a JSON value serialises");
    if bytes.len() > PUSH_MAXIMUM_SIZE {
        return Err(PushPayloadProblem::TooLarge { bytes: bytes.len() });
    }
    Ok(bytes)
}

/// The app a payload names under [`PUSH_TARGET_BUNDLE_KEY`], when it names one.
pub fn push_target_bundle_id(payload: &Value) -> Option<String> {
    let name = payload.get(PUSH_TARGET_BUNDLE_KEY)?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

// MARK: Permissions

/// Something an app has to ask the user for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrivacyService {
    /// Every service below at once.
    All,
    Calendar,
    /// Name, phone number and email of chosen contacts only.
    ContactsLimited,
    Contacts,
    /// Location while the app is in use.
    Location,
    /// Location at all times.
    LocationAlways,
    /// Adding to the photo library without reading it.
    PhotosAdd,
    Photos,
    MediaLibrary,
    Microphone,
    Motion,
    Reminders,
    Siri,
    Camera,
    Notifications,
    NotificationsCritical,
    PhotosLimited,
    Speech,
    FaceId,
    UserTracking,
    HomeKit,
}

impl PrivacyService {
    pub const ALL: [Self; 21] = [
        Self::All,
        Self::Calendar,
        Self::ContactsLimited,
        Self::Contacts,
        Self::Location,
        Self::LocationAlways,
        Self::PhotosAdd,
        Self::Photos,
        Self::MediaLibrary,
        Self::Microphone,
        Self::Motion,
        Self::Reminders,
        Self::Siri,
        Self::Camera,
        Self::Notifications,
        Self::NotificationsCritical,
        Self::PhotosLimited,
        Self::Speech,
        Self::FaceId,
        Self::UserTracking,
        Self::HomeKit,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Calendar => "calendar",
            Self::ContactsLimited => "contacts-limited",
            Self::Contacts => "contacts",
            Self::Location => "location",
            Self::LocationAlways => "location-always",
            Self::PhotosAdd => "photos-add",
            Self::Photos => "photos",
            Self::MediaLibrary => "media-library",
            Self::Microphone => "microphone",
            Self::Motion => "motion",
            Self::Reminders => "reminders",
            Self::Siri => "siri",
            Self::Camera => "camera",
            Self::Notifications => "notifications",
            Self::NotificationsCritical => "notifications-critical",
            Self::PhotosLimited => "photos-limited",
            Self::Speech => "speech",
            Self::FaceId => "face-id",
            Self::UserTracking => "user-tracking",
            Self::HomeKit => "home-kit",
        }
    }

    pub fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(|service| service.as_str()).collect()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|service| service.as_str() == name)
    }
}

/// What to do with an app's answer to a permission prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionChange {
    /// Allow, without the app asking.
    Grant,
    /// Refuse, without the app asking.
    Revoke,
    /// Forget the answer, so the app asks the next time it needs the service.
    Reset,
}

impl PermissionChange {
    pub const ALL: [Self; 3] = [Self::Grant, Self::Revoke, Self::Reset];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grant => "grant",
            Self::Revoke => "revoke",
            Self::Reset => "reset",
        }
    }

    pub fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(|change| change.as_str()).collect()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|change| change.as_str() == name)
    }
}

// MARK: Status bar

macro_rules! named_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The name the platform tools use, which is the Swift raw value.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn names() -> Vec<&'static str> {
                Self::ALL.iter().map(|value| value.as_str()).collect()
            }

            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.as_str() == name)
            }
        }
    };
}

named_enum! {
    /// The data network indicator.
    DataNetwork {
        /// No indicator.
        Hide => "hide",
        Wifi => "wifi",
        ThreeG => "3g",
        FourG => "4g",
        Lte => "lte",
        LteAdvanced => "lte-a",
        LtePlus => "lte+",
        FiveG => "5g",
        FiveGPlus => "5g+",
        FiveGUwb => "5g-uwb",
        FiveGUc => "5g-uc",
    }
}

named_enum! {
    WifiMode {
        Searching => "searching",
        Failed => "failed",
        Active => "active",
    }
}

named_enum! {
    CellularMode {
        NotSupported => "notSupported",
        Searching => "searching",
        Failed => "failed",
        Active => "active",
    }
}

named_enum! {
    BatteryState {
        Charging => "charging",
        Charged => "charged",
        Discharging => "discharging",
    }
}

/// What the status bar shows instead of the real time, signal and battery. A `None` field shows
/// the real value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusBarOverride {
    /// The clock text, e.g. "9:41".
    pub time: Option<String>,
    pub data_network: Option<DataNetwork>,
    pub wifi_mode: Option<WifiMode>,
    pub wifi_bars: Option<u8>,
    pub cellular_mode: Option<CellularMode>,
    pub cellular_bars: Option<u8>,
    /// The carrier's name. An empty string shows none.
    pub operator_name: Option<String>,
    pub battery_state: Option<BatteryState>,
    pub battery_level: Option<u8>,
}

impl StatusBarOverride {
    pub const WIFI_BARS_MAX: i64 = 3;
    pub const CELLULAR_BARS_MAX: i64 = 4;
    pub const BATTERY_LEVEL_MAX: i64 = 100;

    /// True when every field is `None`.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The status bar of Apple's own screenshots: 9:41, full Wi-Fi and cellular signal, no
    /// carrier name, a full battery.
    pub fn clean() -> Self {
        Self {
            time: Some("9:41".into()),
            data_network: Some(DataNetwork::Wifi),
            wifi_mode: Some(WifiMode::Active),
            wifi_bars: Some(3),
            cellular_mode: Some(CellularMode::Active),
            cellular_bars: Some(4),
            operator_name: Some(String::new()),
            battery_state: Some(BatteryState::Charged),
            battery_level: Some(100),
        }
    }

    /// The fields that are set, as "time 9:41, data network wifi, …", for the agent to read back.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(time) = &self.time {
            parts.push(format!("time {time}"));
        }
        if let Some(network) = self.data_network {
            parts.push(format!("data network {}", network.as_str()));
        }
        if let Some(mode) = self.wifi_mode {
            parts.push(format!("Wi-Fi {}", mode.as_str()));
        }
        if let Some(bars) = self.wifi_bars {
            parts.push(format!("Wi-Fi bars {bars}"));
        }
        if let Some(mode) = self.cellular_mode {
            parts.push(format!("cellular {}", mode.as_str()));
        }
        if let Some(bars) = self.cellular_bars {
            parts.push(format!("cellular bars {bars}"));
        }
        if let Some(name) = &self.operator_name {
            if name.is_empty() {
                parts.push("no carrier name".into());
            } else {
                parts.push(format!("carrier {name}"));
            }
        }
        if let Some(state) = self.battery_state {
            parts.push(format!("battery {}", state.as_str()));
        }
        if let Some(level) = self.battery_level {
            parts.push(format!("battery level {level}%"));
        }
        parts.join(", ")
    }
}

// MARK: Relaunching in another language or time zone

/// The language, region and time zone an app is started with, in place of the device's own.
/// They last for that launch only and change nothing on the device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchOverrides {
    /// A language tag, e.g. "fr" or "zh-Hans".
    pub language: Option<String>,
    /// A locale identifier, e.g. "fr_FR".
    pub locale: Option<String>,
    // TIME ZONE: whether `TZ` really changes a simulator app's time zone is being checked
    // separately, and the field may be taken out. Everything that mentions it is marked
    // `TIME ZONE`: this field, `time_zone_environment` below, the schema entry and the parsing in
    // `tools/app_actions.rs`, and the tests.
    /// A time zone identifier, e.g. "Europe/Paris".
    pub time_zone: Option<String>,
}

impl LaunchOverrides {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `options` with these overrides added, as `LaunchOverrides.applied(to:)` does in Swift:
    /// the language and locale as the launch arguments `-AppleLanguages` and `-AppleLocale`, the
    /// time zone as the `TZ` environment variable.
    pub fn applied(&self, mut options: AppLaunchOptions) -> AppLaunchOptions {
        if let Some(language) = &self.language {
            options.arguments.push("-AppleLanguages".into());
            options.arguments.push(format!("({language})"));
        }
        if let Some(locale) = &self.locale {
            options.arguments.push("-AppleLocale".into());
            options.arguments.push(locale.clone());
        }
        // TIME ZONE
        if let Some((name, value)) = self.time_zone.as_deref().map(time_zone_environment) {
            options
                .environment
                .retain(|(existing, _)| *existing != name);
            options.environment.push((name.into(), value));
        }
        options
    }
}

/// TIME ZONE: the environment variable that carries the time zone, and its value.
fn time_zone_environment(time_zone: &str) -> (&'static str, String) {
    ("TZ", time_zone.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_are_the_swift_raw_values() {
        assert_eq!(
            PrivacyService::names(),
            [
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
            ]
        );
        assert_eq!(PermissionChange::names(), ["grant", "revoke", "reset"]);
        assert_eq!(
            DataNetwork::names(),
            [
                "hide", "wifi", "3g", "4g", "lte", "lte-a", "lte+", "5g", "5g+", "5g-uwb", "5g-uc"
            ]
        );
        assert_eq!(WifiMode::names(), ["searching", "failed", "active"]);
        assert_eq!(
            CellularMode::names(),
            ["notSupported", "searching", "failed", "active"]
        );
        assert_eq!(
            BatteryState::names(),
            ["charging", "charged", "discharging"]
        );
        for service in PrivacyService::ALL {
            assert_eq!(PrivacyService::from_name(service.as_str()), Some(service));
        }
        assert_eq!(DataNetwork::from_name("lte+"), Some(DataNetwork::LtePlus));
        assert_eq!(DataNetwork::from_name("6g"), None);
    }

    #[test]
    fn a_payload_needs_an_aps_object_and_fits_in_4096_bytes() {
        let ok = json!({"aps": {"alert": "Hi"}});
        assert_eq!(
            push_payload_bytes(&ok).unwrap(),
            br#"{"aps":{"alert":"Hi"}}"#
        );
        assert_eq!(
            push_payload_bytes(&json!([1, 2])),
            Err(PushPayloadProblem::NotAnObject)
        );
        assert_eq!(
            push_payload_bytes(&json!("text")),
            Err(PushPayloadProblem::NotAnObject)
        );
        assert_eq!(
            push_payload_bytes(&json!({"alert": "Hi"})),
            Err(PushPayloadProblem::MissingAps)
        );
        assert_eq!(
            push_payload_bytes(&json!({"aps": "Hi"})),
            Err(PushPayloadProblem::MissingAps)
        );
        // `{"aps":{},"x":"…"}` is 17 bytes around the filler.
        let fits = json!({"aps": {}, "x": "a".repeat(PUSH_MAXIMUM_SIZE - 17)});
        assert_eq!(push_payload_bytes(&fits).unwrap().len(), PUSH_MAXIMUM_SIZE);
        let big = json!({"aps": {}, "x": "a".repeat(PUSH_MAXIMUM_SIZE - 16)});
        assert_eq!(
            push_payload_bytes(&big),
            Err(PushPayloadProblem::TooLarge {
                bytes: PUSH_MAXIMUM_SIZE + 1
            })
        );
    }

    #[test]
    fn the_target_bundle_is_read_from_the_payload() {
        assert_eq!(
            push_target_bundle_id(
                &json!({"aps": {}, "Simulator Target Bundle": " com.example.App "})
            ),
            Some("com.example.App".into())
        );
        assert_eq!(
            push_target_bundle_id(&json!({"aps": {}, "Simulator Target Bundle": "  "})),
            None
        );
        assert_eq!(
            push_target_bundle_id(&json!({"aps": {}, "Simulator Target Bundle": 3})),
            None
        );
        assert_eq!(push_target_bundle_id(&json!({"aps": {}})), None);
    }

    #[test]
    fn the_clean_status_bar_is_apple_s() {
        let clean = StatusBarOverride::clean();
        assert!(!clean.is_empty() && StatusBarOverride::default().is_empty());
        assert_eq!(
            clean.describe(),
            "time 9:41, data network wifi, Wi-Fi active, Wi-Fi bars 3, cellular active, cellular bars 4, no carrier name, battery charged, battery level 100%"
        );
    }

    #[test]
    fn launch_overrides_expand_as_swift_does() {
        let overrides = LaunchOverrides {
            language: Some("zh-Hans".into()),
            locale: Some("zh_CN".into()),
            time_zone: Some("Asia/Shanghai".into()),
        };
        let options = overrides.applied(AppLaunchOptions {
            arguments: vec!["-flag".into()],
            android_extras: Vec::new(),
            environment: vec![("TZ".into(), "UTC".into()), ("A".into(), "b".into())],
            terminate_running: true,
        });
        assert_eq!(
            options.arguments,
            [
                "-flag",
                "-AppleLanguages",
                "(zh-Hans)",
                "-AppleLocale",
                "zh_CN"
            ]
        );
        assert_eq!(
            options.environment,
            [
                ("A".to_owned(), "b".to_owned()),
                ("TZ".to_owned(), "Asia/Shanghai".to_owned())
            ]
        );
        assert!(options.terminate_running);
        assert_eq!(
            LaunchOverrides::default().applied(AppLaunchOptions::default()),
            AppLaunchOptions::default()
        );
    }
}
