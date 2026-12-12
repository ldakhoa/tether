//! Device settings and the simulated location as they cross the boundary: the records Swift's
//! `TetherCore.DeviceSettings` is adapted to, and their conversions to `tether_core::settings`.
//!
//! The audio routes are not here: the core has no tool for them (see `tether_core::settings`).

use tether_core::settings::{
    Appearance, BatteryHealth, BatteryStatus, CellularState, Charger, ColorFilter, ContentSize,
    DeviceSetting, DeviceSettingsState, DeviceSettingsSupport, GeoLocation, NetworkLatency,
    NetworkSpeed, SettingKey, SettingSupport,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAppearance {
    Light,
    Dark,
}

impl From<FfiAppearance> for Appearance {
    fn from(value: FfiAppearance) -> Self {
        match value {
            FfiAppearance::Light => Self::Light,
            FfiAppearance::Dark => Self::Dark,
        }
    }
}

impl From<Appearance> for FfiAppearance {
    fn from(value: Appearance) -> Self {
        match value {
            Appearance::Light => Self::Light,
            Appearance::Dark => Self::Dark,
        }
    }
}

/// `TetherCore.ContentSize`, smallest to largest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiContentSize {
    ExtraSmall,
    Small,
    Medium,
    Large,
    ExtraLarge,
    ExtraExtraLarge,
    ExtraExtraExtraLarge,
    AccessibilityMedium,
    AccessibilityLarge,
    AccessibilityExtraLarge,
    AccessibilityExtraExtraLarge,
    AccessibilityExtraExtraExtraLarge,
}

const SIZES: [(FfiContentSize, ContentSize); 12] = [
    (FfiContentSize::ExtraSmall, ContentSize::ExtraSmall),
    (FfiContentSize::Small, ContentSize::Small),
    (FfiContentSize::Medium, ContentSize::Medium),
    (FfiContentSize::Large, ContentSize::Large),
    (FfiContentSize::ExtraLarge, ContentSize::ExtraLarge),
    (
        FfiContentSize::ExtraExtraLarge,
        ContentSize::ExtraExtraLarge,
    ),
    (
        FfiContentSize::ExtraExtraExtraLarge,
        ContentSize::ExtraExtraExtraLarge,
    ),
    (
        FfiContentSize::AccessibilityMedium,
        ContentSize::AccessibilityMedium,
    ),
    (
        FfiContentSize::AccessibilityLarge,
        ContentSize::AccessibilityLarge,
    ),
    (
        FfiContentSize::AccessibilityExtraLarge,
        ContentSize::AccessibilityExtraLarge,
    ),
    (
        FfiContentSize::AccessibilityExtraExtraLarge,
        ContentSize::AccessibilityExtraExtraLarge,
    ),
    (
        FfiContentSize::AccessibilityExtraExtraExtraLarge,
        ContentSize::AccessibilityExtraExtraExtraLarge,
    ),
];

impl From<FfiContentSize> for ContentSize {
    fn from(value: FfiContentSize) -> Self {
        SIZES
            .iter()
            .find(|(ffi, _)| *ffi == value)
            .map(|(_, core)| *core)
            .expect("every size is listed")
    }
}

impl From<ContentSize> for FfiContentSize {
    fn from(value: ContentSize) -> Self {
        SIZES
            .iter()
            .find(|(_, core)| *core == value)
            .map(|(ffi, _)| *ffi)
            .expect("every size is listed")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiColorFilter {
    None,
    Grayscale,
    Protanopia,
    Deuteranopia,
    Tritanopia,
}

impl From<FfiColorFilter> for ColorFilter {
    fn from(value: FfiColorFilter) -> Self {
        match value {
            FfiColorFilter::None => Self::None,
            FfiColorFilter::Grayscale => Self::Grayscale,
            FfiColorFilter::Protanopia => Self::Protanopia,
            FfiColorFilter::Deuteranopia => Self::Deuteranopia,
            FfiColorFilter::Tritanopia => Self::Tritanopia,
        }
    }
}

impl From<ColorFilter> for FfiColorFilter {
    fn from(value: ColorFilter) -> Self {
        match value {
            ColorFilter::None => Self::None,
            ColorFilter::Grayscale => Self::Grayscale,
            ColorFilter::Protanopia => Self::Protanopia,
            ColorFilter::Deuteranopia => Self::Deuteranopia,
            ColorFilter::Tritanopia => Self::Tritanopia,
        }
    }
}

/// What an emulated battery is plugged into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCharger {
    None,
    Ac,
}

const CHARGERS: [(FfiCharger, Charger); 2] = [
    (FfiCharger::None, Charger::None),
    (FfiCharger::Ac, Charger::Ac),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBatteryStatus {
    Unknown,
    Charging,
    Discharging,
    NotCharging,
    Full,
}

const STATUSES: [(FfiBatteryStatus, BatteryStatus); 5] = [
    (FfiBatteryStatus::Unknown, BatteryStatus::Unknown),
    (FfiBatteryStatus::Charging, BatteryStatus::Charging),
    (FfiBatteryStatus::Discharging, BatteryStatus::Discharging),
    (FfiBatteryStatus::NotCharging, BatteryStatus::NotCharging),
    (FfiBatteryStatus::Full, BatteryStatus::Full),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBatteryHealth {
    Good,
    Overheat,
    Dead,
    Overvoltage,
    Failure,
}

const HEALTHS: [(FfiBatteryHealth, BatteryHealth); 5] = [
    (FfiBatteryHealth::Good, BatteryHealth::Good),
    (FfiBatteryHealth::Overheat, BatteryHealth::Overheat),
    (FfiBatteryHealth::Dead, BatteryHealth::Dead),
    (FfiBatteryHealth::Overvoltage, BatteryHealth::Overvoltage),
    (FfiBatteryHealth::Failure, BatteryHealth::Failure),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCellularState {
    Home,
    Roaming,
    Searching,
    Denied,
    Off,
}

const CELLULAR_STATES: [(FfiCellularState, CellularState); 5] = [
    (FfiCellularState::Home, CellularState::Home),
    (FfiCellularState::Roaming, CellularState::Roaming),
    (FfiCellularState::Searching, CellularState::Searching),
    (FfiCellularState::Denied, CellularState::Denied),
    (FfiCellularState::Off, CellularState::Off),
];

/// Converts both ways through a table of pairs, so every case is listed once.
macro_rules! paired {
    ($ffi:ty, $core:ty, $table:ident) => {
        impl From<$ffi> for $core {
            fn from(value: $ffi) -> Self {
                $table
                    .iter()
                    .find(|(ffi, _)| *ffi == value)
                    .map(|(_, core)| *core)
                    .expect("every case is listed")
            }
        }

        impl From<$core> for $ffi {
            fn from(value: $core) -> Self {
                $table
                    .iter()
                    .find(|(_, core)| *core == value)
                    .map(|(ffi, _)| *ffi)
                    .expect("every case is listed")
            }
        }
    };
}

paired!(FfiCharger, Charger, CHARGERS);
paired!(FfiBatteryStatus, BatteryStatus, STATUSES);
paired!(FfiBatteryHealth, BatteryHealth, HEALTHS);
paired!(FfiCellularState, CellularState, CELLULAR_STATES);

/// An Android emulator's network speed in kbps each way; 0 is no limit.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiNetworkSpeed {
    pub upload_kbps: f64,
    pub download_kbps: f64,
}

impl From<FfiNetworkSpeed> for NetworkSpeed {
    fn from(value: FfiNetworkSpeed) -> Self {
        Self::new(value.upload_kbps, value.download_kbps)
    }
}

impl From<NetworkSpeed> for FfiNetworkSpeed {
    fn from(value: NetworkSpeed) -> Self {
        Self {
            upload_kbps: value.upload_kbps,
            download_kbps: value.download_kbps,
        }
    }
}

/// An Android emulator's added network delay, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkLatency {
    pub minimum_ms: u32,
    pub maximum_ms: u32,
}

impl From<FfiNetworkLatency> for NetworkLatency {
    fn from(value: FfiNetworkLatency) -> Self {
        Self::new(value.minimum_ms, value.maximum_ms)
    }
}

impl From<NetworkLatency> for FfiNetworkLatency {
    fn from(value: NetworkLatency) -> Self {
        Self {
            minimum_ms: value.minimum_ms,
            maximum_ms: value.maximum_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiGeoLocation {
    pub latitude: f64,
    pub longitude: f64,
}

impl From<FfiGeoLocation> for GeoLocation {
    fn from(value: FfiGeoLocation) -> Self {
        Self::new(value.latitude, value.longitude)
    }
}

impl From<GeoLocation> for FfiGeoLocation {
    fn from(value: GeoLocation) -> Self {
        Self {
            latitude: value.latitude,
            longitude: value.longitude,
        }
    }
}

/// One setting to change: `TetherCore.DeviceSetting` without the audio routes.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum FfiDeviceSetting {
    Appearance { value: FfiAppearance },
    ContentSize { value: FfiContentSize },
    IncreaseContrast { on: bool },
    ReduceMotion { on: bool },
    ReduceTransparency { on: bool },
    ShowBorders { on: bool },
    VoiceOver { on: bool },
    SlowAnimations { on: bool },
    ColorFilter { value: FfiColorFilter },
    LiquidGlass { value: f64 },
    Volume { value: f64 },
    BatteryLevel { percent: u8 },
    Charger { value: FfiCharger },
    BatteryStatus { value: FfiBatteryStatus },
    BatteryHealth { value: FfiBatteryHealth },
    NetworkSpeed { value: FfiNetworkSpeed },
    NetworkLatency { value: FfiNetworkLatency },
    CellularData { value: FfiCellularState },
    CellularVoice { value: FfiCellularState },
    SignalStrength { level: u8 },
    AirplaneMode { on: bool },
}

impl From<DeviceSetting> for FfiDeviceSetting {
    fn from(setting: DeviceSetting) -> Self {
        match setting {
            DeviceSetting::Appearance(value) => Self::Appearance {
                value: value.into(),
            },
            DeviceSetting::ContentSize(value) => Self::ContentSize {
                value: value.into(),
            },
            DeviceSetting::IncreaseContrast(on) => Self::IncreaseContrast { on },
            DeviceSetting::ReduceMotion(on) => Self::ReduceMotion { on },
            DeviceSetting::ReduceTransparency(on) => Self::ReduceTransparency { on },
            DeviceSetting::ShowBorders(on) => Self::ShowBorders { on },
            DeviceSetting::VoiceOver(on) => Self::VoiceOver { on },
            DeviceSetting::SlowAnimations(on) => Self::SlowAnimations { on },
            DeviceSetting::ColorFilter(value) => Self::ColorFilter {
                value: value.into(),
            },
            DeviceSetting::LiquidGlass(value) => Self::LiquidGlass { value },
            DeviceSetting::Volume(value) => Self::Volume { value },
            DeviceSetting::BatteryLevel(percent) => Self::BatteryLevel { percent },
            DeviceSetting::Charger(value) => Self::Charger {
                value: value.into(),
            },
            DeviceSetting::BatteryStatus(value) => Self::BatteryStatus {
                value: value.into(),
            },
            DeviceSetting::BatteryHealth(value) => Self::BatteryHealth {
                value: value.into(),
            },
            DeviceSetting::NetworkSpeed(value) => Self::NetworkSpeed {
                value: value.into(),
            },
            DeviceSetting::NetworkLatency(value) => Self::NetworkLatency {
                value: value.into(),
            },
            DeviceSetting::CellularData(value) => Self::CellularData {
                value: value.into(),
            },
            DeviceSetting::CellularVoice(value) => Self::CellularVoice {
                value: value.into(),
            },
            DeviceSetting::SignalStrength(level) => Self::SignalStrength { level },
            DeviceSetting::AirplaneMode(on) => Self::AirplaneMode { on },
        }
    }
}

/// What the device's settings are now. A `None` field is one the device cannot report.
#[derive(Debug, Clone, Copy, PartialEq, Default, uniffi::Record)]
pub struct FfiSettingsState {
    pub appearance: Option<FfiAppearance>,
    pub content_size: Option<FfiContentSize>,
    pub increase_contrast: Option<bool>,
    pub reduce_motion: Option<bool>,
    pub reduce_transparency: Option<bool>,
    pub show_borders: Option<bool>,
    pub voice_over: Option<bool>,
    pub slow_animations: Option<bool>,
    pub color_filter: Option<FfiColorFilter>,
    pub liquid_glass: Option<f64>,
    pub liquid_glass_tint_only: bool,
    pub volume: Option<f64>,
    pub battery_level: Option<u8>,
    pub charger: Option<FfiCharger>,
    pub battery_status: Option<FfiBatteryStatus>,
    pub battery_health: Option<FfiBatteryHealth>,
    pub network_speed: Option<FfiNetworkSpeed>,
    pub network_latency: Option<FfiNetworkLatency>,
    pub cellular_data: Option<FfiCellularState>,
    pub cellular_voice: Option<FfiCellularState>,
    pub signal_strength: Option<u8>,
    pub airplane_mode: Option<bool>,
    pub wifi_on_in_airplane_mode: bool,
    pub simulated_location: Option<FfiGeoLocation>,
}

impl From<FfiSettingsState> for DeviceSettingsState {
    fn from(state: FfiSettingsState) -> Self {
        Self {
            appearance: state.appearance.map(Into::into),
            content_size: state.content_size.map(Into::into),
            increase_contrast: state.increase_contrast,
            reduce_motion: state.reduce_motion,
            reduce_transparency: state.reduce_transparency,
            show_borders: state.show_borders,
            voice_over: state.voice_over,
            slow_animations: state.slow_animations,
            color_filter: state.color_filter.map(Into::into),
            liquid_glass: state.liquid_glass,
            liquid_glass_tint_only: state.liquid_glass_tint_only,
            volume: state.volume,
            battery_level: state.battery_level,
            charger: state.charger.map(Into::into),
            battery_status: state.battery_status.map(Into::into),
            battery_health: state.battery_health.map(Into::into),
            network_speed: state.network_speed.map(Into::into),
            network_latency: state.network_latency.map(Into::into),
            cellular_data: state.cellular_data.map(Into::into),
            cellular_voice: state.cellular_voice.map(Into::into),
            signal_strength: state.signal_strength,
            airplane_mode: state.airplane_mode,
            wifi_on_in_airplane_mode: state.wifi_on_in_airplane_mode,
            simulated_location: state.simulated_location.map(Into::into),
        }
    }
}

/// `TetherCore.DeviceSettingKey` without the audio routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSettingKey {
    Appearance,
    ContentSize,
    IncreaseContrast,
    ReduceMotion,
    ReduceTransparency,
    ShowBorders,
    VoiceOver,
    SlowAnimations,
    ColorFilter,
    LiquidGlass,
    Volume,
    BatteryLevel,
    Charger,
    BatteryStatus,
    BatteryHealth,
    NetworkSpeed,
    NetworkLatency,
    CellularData,
    CellularVoice,
    SignalStrength,
    AirplaneMode,
    SimulatedLocation,
}

impl From<FfiSettingKey> for SettingKey {
    fn from(key: FfiSettingKey) -> Self {
        match key {
            FfiSettingKey::Appearance => Self::Appearance,
            FfiSettingKey::ContentSize => Self::ContentSize,
            FfiSettingKey::IncreaseContrast => Self::IncreaseContrast,
            FfiSettingKey::ReduceMotion => Self::ReduceMotion,
            FfiSettingKey::ReduceTransparency => Self::ReduceTransparency,
            FfiSettingKey::ShowBorders => Self::ShowBorders,
            FfiSettingKey::VoiceOver => Self::VoiceOver,
            FfiSettingKey::SlowAnimations => Self::SlowAnimations,
            FfiSettingKey::ColorFilter => Self::ColorFilter,
            FfiSettingKey::LiquidGlass => Self::LiquidGlass,
            FfiSettingKey::Volume => Self::Volume,
            FfiSettingKey::BatteryLevel => Self::BatteryLevel,
            FfiSettingKey::Charger => Self::Charger,
            FfiSettingKey::BatteryStatus => Self::BatteryStatus,
            FfiSettingKey::BatteryHealth => Self::BatteryHealth,
            FfiSettingKey::NetworkSpeed => Self::NetworkSpeed,
            FfiSettingKey::NetworkLatency => Self::NetworkLatency,
            FfiSettingKey::CellularData => Self::CellularData,
            FfiSettingKey::CellularVoice => Self::CellularVoice,
            FfiSettingKey::SignalStrength => Self::SignalStrength,
            FfiSettingKey::AirplaneMode => Self::AirplaneMode,
            FfiSettingKey::SimulatedLocation => Self::SimulatedLocation,
        }
    }
}

/// Whether the device can change one setting; `reason` says why not.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettingSupport {
    pub key: FfiSettingKey,
    pub supported: bool,
    pub reason: Option<String>,
}

/// `TetherCore.DeviceSettingsSupport`: a setting not listed is unsupported with `fallback_reason`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettingsSupport {
    pub entries: Vec<FfiSettingSupport>,
    pub fallback_reason: String,
}

impl From<FfiSettingsSupport> for DeviceSettingsSupport {
    fn from(support: FfiSettingsSupport) -> Self {
        let mut result = Self::none(support.fallback_reason);
        for entry in support.entries {
            let value = if entry.supported {
                SettingSupport::Supported
            } else {
                SettingSupport::Unsupported(
                    entry
                        .reason
                        .unwrap_or_else(|| DeviceSettingsSupport::DEFAULT_REASON.to_owned()),
                )
            };
            result.set(entry.key.into(), value);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_values_round_trip() {
        for charger in Charger::ALL {
            assert_eq!(Charger::from(FfiCharger::from(charger)), charger);
        }
        for status in BatteryStatus::ALL {
            assert_eq!(BatteryStatus::from(FfiBatteryStatus::from(status)), status);
        }
        for health in BatteryHealth::ALL {
            assert_eq!(BatteryHealth::from(FfiBatteryHealth::from(health)), health);
        }
        let state: DeviceSettingsState = FfiSettingsState {
            battery_level: Some(37),
            charger: Some(FfiCharger::Ac),
            network_speed: Some(FfiNetworkSpeed {
                upload_kbps: 1000.0,
                download_kbps: 500.0,
            }),
            network_latency: Some(FfiNetworkLatency {
                minimum_ms: 100,
                maximum_ms: 300,
            }),
            ..Default::default()
        }
        .into();
        assert_eq!(state.battery_level, Some(37));
        assert_eq!(state.charger, Some(Charger::Ac));
        assert_eq!(state.network_speed, Some(NetworkSpeed::new(1000.0, 500.0)));
        assert_eq!(state.network_latency, Some(NetworkLatency::new(100, 300)));
        assert_eq!(
            FfiDeviceSetting::from(DeviceSetting::BatteryLevel(5)),
            FfiDeviceSetting::BatteryLevel { percent: 5 }
        );
    }

    #[test]
    fn cellular_values_round_trip() {
        for value in CellularState::ALL {
            assert_eq!(CellularState::from(FfiCellularState::from(value)), value);
        }
        let state: DeviceSettingsState = FfiSettingsState {
            cellular_data: Some(FfiCellularState::Roaming),
            cellular_voice: Some(FfiCellularState::Off),
            signal_strength: Some(2),
            ..Default::default()
        }
        .into();
        assert_eq!(state.cellular_data, Some(CellularState::Roaming));
        assert_eq!(state.cellular_voice, Some(CellularState::Off));
        assert_eq!(state.signal_strength, Some(2));
        assert_eq!(
            FfiDeviceSetting::from(DeviceSetting::SignalStrength(3)),
            FfiDeviceSetting::SignalStrength { level: 3 }
        );
    }

    #[test]
    fn every_content_size_round_trips() {
        for size in ContentSize::ALL {
            let ffi: FfiContentSize = size.into();
            assert_eq!(ContentSize::from(ffi), size);
        }
    }

    #[test]
    fn settings_and_locations_convert_both_ways() {
        let setting: FfiDeviceSetting = DeviceSetting::Appearance(Appearance::Dark).into();
        assert_eq!(
            setting,
            FfiDeviceSetting::Appearance {
                value: FfiAppearance::Dark
            }
        );
        assert_eq!(
            FfiDeviceSetting::from(DeviceSetting::Volume(0.25)),
            FfiDeviceSetting::Volume { value: 0.25 }
        );
        let location: GeoLocation = FfiGeoLocation {
            latitude: 1.5,
            longitude: -2.5,
        }
        .into();
        assert_eq!(location, GeoLocation::new(1.5, -2.5));
    }

    #[test]
    fn a_state_and_its_support_arrive_whole() {
        let state: DeviceSettingsState = FfiSettingsState {
            appearance: Some(FfiAppearance::Light),
            content_size: Some(FfiContentSize::AccessibilityLarge),
            slow_animations: Some(true),
            simulated_location: Some(FfiGeoLocation {
                latitude: 10.0,
                longitude: 20.0,
            }),
            ..Default::default()
        }
        .into();
        assert_eq!(state.appearance, Some(Appearance::Light));
        assert_eq!(state.content_size, Some(ContentSize::AccessibilityLarge));
        assert_eq!(state.simulated_location, Some(GeoLocation::new(10.0, 20.0)));
        assert_eq!(state.slow_animations, Some(true));
        assert_eq!(state.volume, None);
        assert_eq!(
            FfiDeviceSetting::from(DeviceSetting::SlowAnimations(true)),
            FfiDeviceSetting::SlowAnimations { on: true }
        );
        assert_eq!(
            SettingKey::from(FfiSettingKey::SlowAnimations),
            SettingKey::SlowAnimations
        );

        let support: DeviceSettingsSupport = FfiSettingsSupport {
            entries: vec![
                FfiSettingSupport {
                    key: FfiSettingKey::Appearance,
                    supported: true,
                    reason: None,
                },
                FfiSettingSupport {
                    key: FfiSettingKey::Volume,
                    supported: false,
                    reason: Some("Plays at the Mac's volume.".into()),
                },
            ],
            fallback_reason: "Not reported.".into(),
        }
        .into();
        assert!(support.is_supported(SettingKey::Appearance));
        assert_eq!(
            support.reason(SettingKey::Volume),
            Some("Plays at the Mac's volume.")
        );
        assert_eq!(
            support.reason(SettingKey::ShowBorders),
            Some("Not reported.")
        );
    }
}
