//! Device settings and the simulated location as they cross the boundary: the records Swift's
//! `TetherCore.DeviceSettings` is adapted to, and their conversions to `tether_core::settings`.
//!
//! The audio routes are not here: the core has no tool for them (see `tether_core::settings`).

use tether_core::settings::{
    Appearance, ColorFilter, ContentSize, DeviceSetting, DeviceSettingsState,
    DeviceSettingsSupport, GeoLocation, SettingKey, SettingSupport,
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
