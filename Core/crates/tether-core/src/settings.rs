//! Device settings and the simulated location, mirroring `TetherCore`'s `DeviceSettings.swift`.
//!
//! The audio routes (`audioOutput`, `audioInput`) are left out on purpose: a route names one of
//! the Mac's audio devices by its Core Audio uid, which an agent has no way to list, so no tool
//! can offer it cleanly.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// The system text size. The names are the ones the platform tools use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentSize {
    ExtraSmall,
    Small,
    Medium,
    /// The system default.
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

impl ContentSize {
    /// From smallest to largest.
    pub const ALL: [Self; 12] = [
        Self::ExtraSmall,
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::ExtraLarge,
        Self::ExtraExtraLarge,
        Self::ExtraExtraExtraLarge,
        Self::AccessibilityMedium,
        Self::AccessibilityLarge,
        Self::AccessibilityExtraLarge,
        Self::AccessibilityExtraExtraLarge,
        Self::AccessibilityExtraExtraExtraLarge,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExtraSmall => "extra-small",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::ExtraLarge => "extra-large",
            Self::ExtraExtraLarge => "extra-extra-large",
            Self::ExtraExtraExtraLarge => "extra-extra-extra-large",
            Self::AccessibilityMedium => "accessibility-medium",
            Self::AccessibilityLarge => "accessibility-large",
            Self::AccessibilityExtraLarge => "accessibility-extra-large",
            Self::AccessibilityExtraExtraLarge => "accessibility-extra-extra-large",
            Self::AccessibilityExtraExtraExtraLarge => "accessibility-extra-extra-extra-large",
        }
    }

    pub fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(|size| size.as_str()).collect()
    }
}

/// A colour filter the device applies to everything it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorFilter {
    None,
    Grayscale,
    /// Red-weak.
    Protanopia,
    /// Green-weak.
    Deuteranopia,
    /// Blue-weak.
    Tritanopia,
}

impl ColorFilter {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Grayscale,
        Self::Protanopia,
        Self::Deuteranopia,
        Self::Tritanopia,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Grayscale => "grayscale",
            Self::Protanopia => "protanopia",
            Self::Deuteranopia => "deuteranopia",
            Self::Tritanopia => "tritanopia",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoLocation {
    pub latitude: f64,
    pub longitude: f64,
}

impl GeoLocation {
    pub const fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude,
            longitude,
        }
    }

    /// A real place: latitude within ±90 and longitude within ±180 (and no NaN).
    pub fn is_valid(&self) -> bool {
        (-90.0..=90.0).contains(&self.latitude) && (-180.0..=180.0).contains(&self.longitude)
    }

    /// `37.3349, -122.0090`, to four decimals (about ten metres).
    pub fn describe(&self) -> String {
        format!("{:.4}, {:.4}", self.latitude, self.longitude)
    }
}

/// One setting to change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeviceSetting {
    Appearance(Appearance),
    ContentSize(ContentSize),
    IncreaseContrast(bool),
    ReduceMotion(bool),
    ReduceTransparency(bool),
    /// Outlines around buttons and controls.
    ShowBorders(bool),
    VoiceOver(bool),
    /// Plays the device's animations about ten times slower, so a transition can be watched.
    SlowAnimations(bool),
    ColorFilter(ColorFilter),
    /// How strongly the glass material is tinted, 0 (clear) to 1 (most opaque).
    LiquidGlass(f64),
    /// The device's sound volume, 0 to 1.
    Volume(f64),
}

/// Names one setting, for asking a device whether it supports it. The order is the order
/// settings are listed to an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingKey {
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
    /// `set_simulated_location` and `play_route`.
    SimulatedLocation,
}

impl SettingKey {
    pub const ALL: [Self; 12] = [
        Self::Appearance,
        Self::ContentSize,
        Self::IncreaseContrast,
        Self::ReduceMotion,
        Self::ReduceTransparency,
        Self::ShowBorders,
        Self::VoiceOver,
        Self::SlowAnimations,
        Self::ColorFilter,
        Self::LiquidGlass,
        Self::Volume,
        Self::SimulatedLocation,
    ];

    /// The name tools use: `text_size` for the content size, `location` for the simulated
    /// location.
    pub fn tool_name(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::ContentSize => "text_size",
            Self::IncreaseContrast => "increase_contrast",
            Self::ReduceMotion => "reduce_motion",
            Self::ReduceTransparency => "reduce_transparency",
            Self::ShowBorders => "show_borders",
            Self::VoiceOver => "voice_over",
            Self::SlowAnimations => "slow_animations",
            Self::ColorFilter => "color_filter",
            Self::LiquidGlass => "liquid_glass",
            Self::Volume => "volume",
            Self::SimulatedLocation => "location",
        }
    }

    /// The settings `set_device_setting` changes, which is every one but the location.
    pub fn changeable() -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(|key| *key != Self::SimulatedLocation)
    }
}

impl DeviceSetting {
    pub fn key(&self) -> SettingKey {
        match self {
            Self::Appearance(_) => SettingKey::Appearance,
            Self::ContentSize(_) => SettingKey::ContentSize,
            Self::IncreaseContrast(_) => SettingKey::IncreaseContrast,
            Self::ReduceMotion(_) => SettingKey::ReduceMotion,
            Self::ReduceTransparency(_) => SettingKey::ReduceTransparency,
            Self::ShowBorders(_) => SettingKey::ShowBorders,
            Self::VoiceOver(_) => SettingKey::VoiceOver,
            Self::SlowAnimations(_) => SettingKey::SlowAnimations,
            Self::ColorFilter(_) => SettingKey::ColorFilter,
            Self::LiquidGlass(_) => SettingKey::LiquidGlass,
            Self::Volume(_) => SettingKey::Volume,
        }
    }

    /// How the value reads in a result: `dark`, `on`, `0.5`.
    pub fn value_text(&self) -> String {
        match self {
            Self::Appearance(value) => value.as_str().into(),
            Self::ContentSize(value) => value.as_str().into(),
            Self::ColorFilter(value) => value.as_str().into(),
            Self::IncreaseContrast(on)
            | Self::ReduceMotion(on)
            | Self::ReduceTransparency(on)
            | Self::ShowBorders(on)
            | Self::VoiceOver(on)
            | Self::SlowAnimations(on) => on_off(*on),
            Self::LiquidGlass(value) | Self::Volume(value) => fraction(*value),
        }
    }
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

fn fraction(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// What the device's settings are now. `None` means the device cannot report or change it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DeviceSettingsState {
    pub appearance: Option<Appearance>,
    pub content_size: Option<ContentSize>,
    pub increase_contrast: Option<bool>,
    pub reduce_motion: Option<bool>,
    pub reduce_transparency: Option<bool>,
    pub show_borders: Option<bool>,
    pub voice_over: Option<bool>,
    pub slow_animations: Option<bool>,
    pub color_filter: Option<ColorFilter>,
    pub liquid_glass: Option<f64>,
    /// The device offers Clear and Tinted as its only choices.
    pub liquid_glass_tint_only: bool,
    pub volume: Option<f64>,
    /// The place the device is told it is at; `None` when it uses its own location.
    pub simulated_location: Option<GeoLocation>,
}

impl DeviceSettingsState {
    /// Whether the field for `key` has a value.
    pub fn reports(&self, key: SettingKey) -> bool {
        match key {
            SettingKey::SimulatedLocation => self.simulated_location.is_some(),
            _ => self.value_text(key).is_some(),
        }
    }

    /// The current value of `key` as the tools show it. `None` when the device does not report
    /// it, and for the location when none is set.
    pub fn value_text(&self, key: SettingKey) -> Option<String> {
        match key {
            SettingKey::Appearance => self.appearance.map(|v| v.as_str().into()),
            SettingKey::ContentSize => self.content_size.map(|v| v.as_str().into()),
            SettingKey::IncreaseContrast => self.increase_contrast.map(on_off),
            SettingKey::ReduceMotion => self.reduce_motion.map(on_off),
            SettingKey::ReduceTransparency => self.reduce_transparency.map(on_off),
            SettingKey::ShowBorders => self.show_borders.map(on_off),
            SettingKey::VoiceOver => self.voice_over.map(on_off),
            SettingKey::SlowAnimations => self.slow_animations.map(on_off),
            SettingKey::ColorFilter => self.color_filter.map(|v| v.as_str().into()),
            SettingKey::LiquidGlass => self.liquid_glass.map(fraction),
            SettingKey::Volume => self.volume.map(fraction),
            SettingKey::SimulatedLocation => self.simulated_location.map(|l| l.describe()),
        }
    }
}

/// Whether a device can change one setting, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingSupport {
    Supported,
    /// One user-facing sentence, e.g. "The iOS Simulator's display does not apply colour filters."
    Unsupported(String),
}

/// Which settings a device can change, with a reason for each one it cannot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSettingsSupport {
    /// Settings missing from here are unsupported with `fallback_reason`.
    pub entries: HashMap<SettingKey, SettingSupport>,
    pub fallback_reason: String,
}

impl DeviceSettingsSupport {
    pub const DEFAULT_REASON: &'static str = "This device does not report this setting.";

    /// Every setting unsupported for the same reason.
    pub fn none(reason: impl Into<String>) -> Self {
        Self {
            entries: HashMap::new(),
            fallback_reason: reason.into(),
        }
    }

    /// Every setting supported.
    pub fn all() -> Self {
        Self {
            entries: SettingKey::ALL
                .into_iter()
                .map(|key| (key, SettingSupport::Supported))
                .collect(),
            fallback_reason: Self::DEFAULT_REASON.into(),
        }
    }

    pub fn set(&mut self, key: SettingKey, support: SettingSupport) {
        self.entries.insert(key, support);
    }

    pub fn is_supported(&self, key: SettingKey) -> bool {
        matches!(self.entries.get(&key), Some(SettingSupport::Supported))
    }

    /// Why `key` cannot be changed; `None` when it can.
    pub fn reason(&self, key: SettingKey) -> Option<&str> {
        match self.entries.get(&key) {
            Some(SettingSupport::Supported) => None,
            Some(SettingSupport::Unsupported(reason)) => Some(reason),
            None => Some(&self.fallback_reason),
        }
    }

    pub fn supported_keys(&self) -> Vec<SettingKey> {
        SettingKey::ALL
            .into_iter()
            .filter(|key| self.is_supported(*key))
            .collect()
    }

    /// What can be inferred from a settings read: a field with a value is supported, a missing
    /// one is not. The location goes by `supports_location`, because its field is empty
    /// whenever no location is set.
    pub fn inferred(state: &DeviceSettingsState, supports_location: bool) -> Self {
        let mut support = Self::none(Self::DEFAULT_REASON);
        for key in SettingKey::changeable().filter(|key| state.reports(*key)) {
            support.set(key, SettingSupport::Supported);
        }
        support.set(
            SettingKey::SimulatedLocation,
            if supports_location {
                SettingSupport::Supported
            } else {
                SettingSupport::Unsupported("This device cannot simulate a location.".into())
            },
        );
        support
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_are_checked_against_the_globe() {
        assert!(GeoLocation::new(37.3349, -122.009).is_valid());
        assert!(GeoLocation::new(90.0, 180.0).is_valid());
        assert!(!GeoLocation::new(90.1, 0.0).is_valid());
        assert!(!GeoLocation::new(0.0, -180.5).is_valid());
        assert!(!GeoLocation::new(f64::NAN, 0.0).is_valid());
    }

    #[test]
    fn values_read_the_way_tools_show_them() {
        assert_eq!(DeviceSetting::Volume(0.5).value_text(), "0.5");
        assert_eq!(DeviceSetting::LiquidGlass(1.0).value_text(), "1");
        assert_eq!(DeviceSetting::LiquidGlass(0.0).value_text(), "0");
        assert_eq!(DeviceSetting::VoiceOver(true).value_text(), "on");
        assert_eq!(DeviceSetting::SlowAnimations(false).value_text(), "off");
        assert_eq!(
            DeviceSetting::SlowAnimations(true).key().tool_name(),
            "slow_animations"
        );
        assert_eq!(
            DeviceSetting::ContentSize(ContentSize::AccessibilityLarge).value_text(),
            "accessibility-large"
        );
        let state = DeviceSettingsState {
            appearance: Some(Appearance::Dark),
            ..Default::default()
        };
        assert_eq!(
            state.value_text(SettingKey::Appearance).as_deref(),
            Some("dark")
        );
        assert!(!state.reports(SettingKey::Volume));
    }

    #[test]
    fn support_is_inferred_from_what_a_read_reports() {
        let state = DeviceSettingsState {
            appearance: Some(Appearance::Light),
            ..Default::default()
        };
        let support = DeviceSettingsSupport::inferred(&state, true);
        assert_eq!(
            support.supported_keys(),
            vec![SettingKey::Appearance, SettingKey::SimulatedLocation]
        );
        assert_eq!(
            support.reason(SettingKey::Volume),
            Some(DeviceSettingsSupport::DEFAULT_REASON)
        );
    }
}
