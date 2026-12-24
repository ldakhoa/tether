//! What a fleet hold changed on a device that stays on this Mac, and how it goes back to what it
//! was before the next person or job gets the device.
//!
//! The old value is read before the first change of its kind and kept until it is back: a later
//! change of the same thing keeps the first value. The list is plain data, so the Mac can write
//! it to disk before it changes anything and still finish the work after it was killed.
//!
//! What belongs to an app stays, as any data of an installed app does: its preferences, its
//! notifications, received messages, and the keychain items it lost.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::settings::SettingsCall;
use crate::app_actions::{PermissionChange, PrivacyService};
use crate::device::{DeviceRegistry, DeviceSession};
use crate::locale::DeviceLocale;
use crate::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DeviceState, DeviceUtility, EmulatorEvent,
};
use crate::settings::{
    DeviceSetting, DeviceSettingsState, DeviceSettingsSupport, GeoLocation, SettingKey,
};

/// The most things one hold may change. There are about thirty kinds; the rest is room for the
/// permissions of many apps and many callers' numbers.
pub const MAX_CHANGES: usize = 128;

/// What [`DeviceUtility::Setting`] takes to read, rather than change, a device's time zone. The
/// answer is empty while the device follows its default.
pub const READ_TIME_ZONE: &str = "timezone_read";
/// The same for whether a face or finger is enrolled: `true` or `false`.
pub const READ_ENROLMENT: &str = "biometric_enrolled";
/// Without a value, require an enabled location switch. With "on", recover it after
/// an interrupted provider check, even if no position was sent.
const LOCATION_SWITCH: &str = "location_switch";
/// With no value, check that the host can refresh Android's last known position.
/// With coordinates, wait for the providers to confirm them before the next hold.
const LOCATION_CACHE: &str = "location_cache";

/// Where an Android emulator is until someone moves it. The emulator has no command that takes a
/// position back, so this one is sent instead.
const EMULATOR_START: GeoLocation = GeoLocation::new(37.421_998_3, -122.084);
/// A fixed public location in Cupertino. Clearing simulation alone leaves the last
/// fix available to Core Location in the next hold.
const SIMULATOR_START: GeoLocation = GeoLocation::new(37.331_7, -122.030_1);

/// The battery settings, which an emulator changes together: the last one first when they go back.
const BATTERY: [SettingKey; 4] = [
    SettingKey::BatteryHealth,
    SettingKey::BatteryStatus,
    SettingKey::Charger,
    SettingKey::BatteryLevel,
];

/// One thing to put back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "undo", rename_all = "snake_case")]
pub enum Undo {
    LocationSwitch,
    Location {
        before: Option<[f64; 2]>,
    },
    StatusBar,
    /// A device setting by its tool name, with the value `set_device_setting` takes.
    Setting {
        setting: String,
        value: Value,
    },
    Language {
        language: String,
        region: Option<String>,
    },
    TimeZone {
        /// None while the device followed its default.
        zone: Option<String>,
    },
    Biometrics {
        sensor: String,
        enrolled: bool,
    },
    /// Every decision the device had recorded for one app: service and `granted` or `denied`.
    Permissions {
        app: String,
        decisions: Vec<(String, String)>,
    },
    /// A call that rings until it ends.
    Call {
        number: String,
    },
}

impl Undo {
    /// Whether both put back the same thing, so the older value counts.
    fn same_thing(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Setting { setting: a, .. }, Self::Setting { setting: b, .. })
            | (Self::Permissions { app: a, .. }, Self::Permissions { app: b, .. })
            | (Self::Call { number: a }, Self::Call { number: b }) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

/// Why a step must not run on a device that stays: its old value is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// The device does not have what the step changes.
    NotThisDevice,
    /// It has it, but its present value could not be read.
    Now,
    /// The emulator did not report an enabled location switch.
    LocationUnavailable,
}

impl From<DeviceError> for Unreadable {
    fn from(error: DeviceError) -> Self {
        match error {
            DeviceError::Unsupported(_) => Self::NotThisDevice,
            _ => Self::Now,
        }
    }
}

/// What one hold has to put back on its device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Changes {
    pub device: String,
    undo: Vec<Undo>,
    /// Whether the hold left the device on, known once putting back began: a device that was off
    /// is turned off again.
    #[serde(default)]
    left_on: Option<bool>,
}

impl Changes {
    pub fn new(device: impl Into<String>) -> Self {
        Self {
            device: device.into(),
            undo: Vec::new(),
            left_on: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty() && self.left_on.is_none()
    }

    /// Adds what is not in the list yet. False, with nothing added, when the list is full.
    pub fn add(&mut self, undo: Vec<Undo>) -> bool {
        let new: Vec<Undo> = undo
            .into_iter()
            .filter(|undo| !self.undo.iter().any(|known| known.same_thing(undo)))
            .collect();
        if self.undo.len() + new.len() > MAX_CHANGES {
            return false;
        }
        self.undo.extend(new);
        true
    }

    /// The call from `number` was ended by its own step.
    pub fn call_ended(&mut self, number: &str) {
        self.undo
            .retain(|undo| !matches!(undo, Undo::Call { number: known } if known == number));
    }

    /// Puts everything back, and says whether it is. What failed stays in the list for the next
    /// try. A device that is gone needs nothing.
    pub async fn put_back(&mut self, registry: &DeviceRegistry) -> bool {
        if self.is_empty() {
            return true;
        }
        let device = match registry.listed_virtual_device(&self.device).await {
            Ok(Some(device)) => device,
            Ok(None) => {
                self.undo.clear();
                self.left_on = None;
                return true;
            }
            // Not listed for now is not gone.
            Err(_) => return false,
        };
        let on = match device.state {
            DeviceState::Booted => true,
            DeviceState::Shutdown => false,
            _ => return false,
        };
        if !on {
            // A call does not outlive the emulator it rang on.
            self.undo.retain(|undo| !matches!(undo, Undo::Call { .. }));
            if self.undo.is_empty() {
                self.left_on = None;
                return true;
            }
        }
        // Off now means off afterwards, also when an earlier try found it on: the end of the hold
        // may have turned it off between the two.
        let left_on = on && *self.left_on.get_or_insert(true);
        self.left_on = Some(left_on);
        if !self.undo.is_empty() && !self.back_on(registry, &device).await {
            return false;
        }
        if !left_on && registry.shutdown(&self.device).await.is_err() {
            return false;
        }
        self.left_on = None;
        true
    }

    /// Turns the device on when it is off and puts each thing back, the last change first.
    async fn back_on(&mut self, registry: &DeviceRegistry, device: &DeviceDescriptor) -> bool {
        let id = self.device.clone();
        if !device.is_booted() && registry.boot(&id).await.is_err() {
            return false;
        }
        let Ok(session) = registry.session(&id).await else {
            return false;
        };
        let mut left = Vec::new();
        for undo in std::mem::take(&mut self.undo).into_iter().rev() {
            if put_one_back(session.as_ref(), device, &undo).await.is_err() {
                left.push(undo);
            }
        }
        left.reverse();
        self.undo = left;
        self.undo.is_empty()
    }
}

/// What `tool` with `arguments` is about to change on the device, with its present value. Empty
/// for a step that changes nothing of the device itself.
pub async fn before(
    changes: &Changes,
    session: &dyn DeviceSession,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<Vec<Undo>, Unreadable> {
    let text = |key: &str| arguments.get(key).and_then(Value::as_str);
    Ok(match tool {
        "set_location" | "clear_location" | "play_route" => {
            // A hold needs one original position. Probing again would wait for a fresh
            // GPS fix at every step, including when switching from a route to a point.
            if changes
                .undo
                .iter()
                .any(|undo| matches!(undo, Undo::Location { .. }))
            {
                return Ok(Vec::new());
            }
            vec![location(session).await?]
        }
        "set_status_bar" | "clear_status_bar" => vec![Undo::StatusBar],
        "set_device_setting" => {
            let key = SettingKey::changeable()
                .find(|key| Some(key.tool_name()) == text("setting"))
                .ok_or(Unreadable::NotThisDevice)?;
            let support = session.settings_support().await;
            if !support.is_supported(key) {
                return Err(Unreadable::NotThisDevice);
            }
            settings_before(&support, &session.settings().await?, key)?
        }
        "set_device_language" => vec![language(session).await?],
        "set_time_zone" => vec![time_zone(session).await?],
        "simulate_biometric" if matches!(text("action"), Some("enroll" | "unenroll")) => {
            let sensor = text("sensor").ok_or(Unreadable::NotThisDevice)?;
            let enrolled = match utility(session, READ_ENROLMENT, None).await?.trim() {
                "true" => true,
                "false" => false,
                _ => return Err(Unreadable::Now),
            };
            vec![Undo::Biometrics {
                sensor: sensor.to_owned(),
                enrolled,
            }]
        }
        "set_app_permission" => {
            let app = text("bundle_id").ok_or(Unreadable::NotThisDevice)?;
            vec![permissions(session, app).await?]
        }
        "incoming_call" if text("action") == Some("ring") => vec![Undo::Call {
            number: text("number").ok_or(Unreadable::NotThisDevice)?.to_owned(),
        }],
        _ => Vec::new(),
    })
}

/// The present value of every setting that a change of `key` changes. One that the device has and
/// does not report stops the step: left out, it would never go back.
fn settings_before(
    support: &DeviceSettingsSupport,
    state: &DeviceSettingsState,
    key: SettingKey,
) -> Result<Vec<Undo>, Unreadable> {
    let together = BATTERY
        .into_iter()
        .filter(|other| BATTERY.contains(&key) && support.is_supported(*other));
    let alone = Some(key).filter(|key| !BATTERY.contains(key));
    together
        .chain(alone)
        .map(|key| setting(state, key).ok_or(Unreadable::Now))
        .collect()
}

async fn location(session: &dyn DeviceSession) -> Result<Undo, Unreadable> {
    let state = session.settings().await?;
    if session.device().kind == DeviceKind::Emulator {
        utility(session, LOCATION_SWITCH, None)
            .await
            .map_err(|_| Unreadable::LocationUnavailable)?;
    }
    Ok(Undo::Location {
        before: state
            .simulated_location
            .map(|at| [at.latitude, at.longitude]),
    })
}

/// Run only once the switch is recorded. Android may need to restart its providers
/// to deliver a fresh fix when no app on the emulator is listening.
pub async fn probe_location(session: &dyn DeviceSession) -> Result<(), DeviceError> {
    utility(session, LOCATION_CACHE, None).await.map(|_| ())
}

/// Do not acknowledge the requested position while a newly opened app can still
/// see the fix from the initial check.
pub async fn confirm_location(
    session: &dyn DeviceSession,
    arguments: &Map<String, Value>,
) -> Result<(), DeviceError> {
    if session.device().kind == DeviceKind::Emulator {
        // A route point can be in flight while the step replaces it. Compare the
        // provider caches with the caller's requested position, never the last point.
        let args = Args::new("set_location", arguments);
        let Ok(SettingsCall::SetLocation(at)) = SettingsCall::parse(Tool::SetLocation, &args)
        else {
            return Err(DeviceError::OperationFailed(
                "The requested position is invalid.".into(),
            ));
        };
        let position = format!("{},{}", at.latitude, at.longitude);
        utility(session, "location_fix", Some(&position)).await?;
    }
    Ok(())
}

async fn language(session: &dyn DeviceSession) -> Result<Undo, Unreadable> {
    let DeviceLocale { language, region } = session.locale().await?;
    Ok(Undo::Language { language, region })
}

async fn time_zone(session: &dyn DeviceSession) -> Result<Undo, Unreadable> {
    let zone = utility(session, READ_TIME_ZONE, None).await?;
    let zone = zone.trim();
    Ok(Undo::TimeZone {
        zone: (!zone.is_empty()).then(|| zone.to_owned()),
    })
}

/// Every decision recorded for `app`. One that cannot be made again the same way is unreadable.
async fn permissions(session: &dyn DeviceSession, app: &str) -> Result<Undo, Unreadable> {
    let listed = session.list_app_permissions(Some(app)).await?;
    let entries = listed["entries"].as_array().ok_or(Unreadable::Now)?;
    let mut decisions = Vec::new();
    for entry in entries {
        if entry["bundle_id"].as_str() != Some(app) {
            continue;
        }
        let service = entry["service"]
            .as_str()
            .and_then(PrivacyService::from_name)
            .ok_or(Unreadable::Now)?;
        let (service, decision) = match (service, entry["authorization"].as_str()) {
            (service, Some(decision @ ("granted" | "denied"))) => (service, decision),
            (PrivacyService::Photos | PrivacyService::PhotosLimited, Some("limited")) => {
                (PrivacyService::PhotosLimited, "granted")
            }
            (PrivacyService::Contacts | PrivacyService::ContactsLimited, Some("limited")) => {
                (PrivacyService::ContactsLimited, "granted")
            }
            _ => return Err(Unreadable::Now),
        };
        decisions.push((service.as_str().to_owned(), decision.to_owned()));
    }
    Ok(Undo::Permissions {
        app: app.to_owned(),
        decisions,
    })
}

/// The present value of one setting in the form `set_device_setting` takes. None when the device
/// does not report it.
fn setting(state: &DeviceSettingsState, key: SettingKey) -> Option<Undo> {
    let on_off = |value: Option<bool>| value.map(Value::from);
    let value = match key {
        SettingKey::IncreaseContrast => on_off(state.increase_contrast),
        SettingKey::ReduceMotion => on_off(state.reduce_motion),
        SettingKey::ReduceTransparency => on_off(state.reduce_transparency),
        SettingKey::ShowBorders => on_off(state.show_borders),
        SettingKey::VoiceOver => on_off(state.voice_over),
        SettingKey::SlowAnimations => on_off(state.slow_animations),
        SettingKey::AirplaneMode => on_off(state.airplane_mode),
        // The shown text of these is rounded.
        SettingKey::LiquidGlass => state.liquid_glass.map(|value| json!(value)),
        SettingKey::Volume => state.volume.map(|value| json!(value)),
        SettingKey::BatteryLevel => state.battery_level.map(|value| json!(value)),
        SettingKey::SignalStrength => state.signal_strength.map(|value| json!(value)),
        SettingKey::SimulatedLocation => None,
        _ => state.value_text(key).map(Value::from),
    }?;
    Some(Undo::Setting {
        setting: key.tool_name().to_owned(),
        value,
    })
}

/// The setting an [`Undo::Setting`] stands for, by the tool's own rules.
fn parsed(setting: &str, value: &Value) -> Option<DeviceSetting> {
    let arguments = Map::from_iter([
        ("setting".to_owned(), json!(setting)),
        ("value".to_owned(), value.clone()),
    ]);
    let args = Args::new("set_device_setting", &arguments);
    match SettingsCall::parse(Tool::SetDeviceSetting, &args) {
        Ok(SettingsCall::Set(setting)) => Some(setting),
        _ => None,
    }
}

async fn put_one_back(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    undo: &Undo,
) -> Result<(), DeviceError> {
    match undo {
        Undo::LocationSwitch => {
            utility(session, LOCATION_SWITCH, Some("on")).await?;
            Ok(())
        }
        Undo::Location { before } => {
            let start = match before {
                Some(at) => GeoLocation::new(at[0], at[1]),
                None if device.kind == DeviceKind::Emulator => EMULATOR_START,
                None => SIMULATOR_START,
            };
            session.set_simulated_location(Some(start)).await?;
            if device.kind == DeviceKind::Emulator {
                let position = format!("{},{}", start.latitude, start.longitude);
                utility(session, LOCATION_CACHE, Some(&position)).await?;
            }
            if before.is_none() {
                session.set_simulated_location(None).await?;
            }
            Ok(())
        }
        Undo::StatusBar => session.set_status_bar_override(None).await,
        Undo::Setting {
            setting: name,
            value,
        } => {
            let Some(wanted) = parsed(name, value) else {
                // Written by another version of Tether. Trying again would not read it either.
                return Ok(());
            };
            // Skip what did not change: some settings restart parts of the system.
            if setting(&session.settings().await?, wanted.key()).as_ref() == Some(undo) {
                return Ok(());
            }
            session.apply_setting(wanted).await
        }
        Undo::Language { language, region } => {
            let wanted = DeviceLocale::new(language.clone(), region.clone());
            if session.locale().await? == wanted {
                return Ok(());
            }
            session.set_locale(&wanted).await.map(|_| ())
        }
        Undo::TimeZone { zone } => {
            let value = zone.as_deref().unwrap_or("reset");
            utility(session, "timezone", Some(value)).await.map(|_| ())
        }
        Undo::Biometrics { sensor, enrolled } => {
            let value = if *enrolled { "enroll" } else { "unenroll" };
            utility(session, sensor, Some(value)).await.map(|_| ())
        }
        Undo::Permissions { app, decisions } => {
            // An app that left the device took its permissions with it.
            if !session
                .installed_apps()
                .await?
                .iter()
                .any(|item| item.bundle_id == *app)
            {
                return Ok(());
            }
            session
                .change_permission(PermissionChange::Reset, PrivacyService::All, Some(app))
                .await?;
            for (service, decision) in decisions {
                let Some(service) = PrivacyService::from_name(service) else {
                    continue;
                };
                let change = if decision == "granted" {
                    PermissionChange::Grant
                } else {
                    PermissionChange::Revoke
                };
                session
                    .change_permission(change, service, Some(app))
                    .await?;
            }
            Ok(())
        }
        Undo::Call { number } => {
            // The emulator refuses to end a call that is over already, and one that still rings
            // ends when the emulator stops. Neither is worth keeping the device back for.
            let _ = session
                .send_emulator_event(&EmulatorEvent::EndCall {
                    number: number.clone(),
                })
                .await;
            Ok(())
        }
    }
}

async fn utility(
    session: &dyn DeviceSession,
    action: &str,
    value: Option<&str>,
) -> Result<String, DeviceError> {
    session
        .device_utility(&DeviceUtility::Setting {
            action: action.to_owned(),
            value: value.map(str::to_owned),
            bundle_id: None,
        })
        .await
}

#[cfg(test)]
mod tests;
