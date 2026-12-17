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

/// What an emulated battery is plugged into. The emulator's battery has only a mains (AC)
/// charger: it reports a USB or wireless one as AC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Charger {
    None,
    Ac,
}

impl Charger {
    pub const ALL: [Self; 2] = [Self::None, Self::Ac];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ac => "ac",
        }
    }
}

/// What an emulated battery says it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BatteryStatus {
    Unknown,
    Charging,
    Discharging,
    NotCharging,
    Full,
}

impl BatteryStatus {
    pub const ALL: [Self; 5] = [
        Self::Unknown,
        Self::Charging,
        Self::Discharging,
        Self::NotCharging,
        Self::Full,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Charging => "charging",
            Self::Discharging => "discharging",
            Self::NotCharging => "not-charging",
            Self::Full => "full",
        }
    }
}

/// The health an emulated battery reports, with the names Android's battery service uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BatteryHealth {
    Good,
    Overheat,
    Dead,
    Overvoltage,
    /// An unspecified failure.
    Failure,
}

impl BatteryHealth {
    pub const ALL: [Self; 5] = [
        Self::Good,
        Self::Overheat,
        Self::Dead,
        Self::Overvoltage,
        Self::Failure,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Overheat => "overheat",
            Self::Dead => "dead",
            Self::Overvoltage => "overvoltage",
            Self::Failure => "failure",
        }
    }
}

/// How an emulator's cellular radio is registered, for data or for voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellularState {
    /// On the SIM's own network.
    Home,
    Roaming,
    Searching,
    /// The network refused the registration.
    Denied,
    /// Not registered at all.
    Off,
}

impl CellularState {
    pub const ALL: [Self; 5] = [
        Self::Home,
        Self::Roaming,
        Self::Searching,
        Self::Denied,
        Self::Off,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Roaming => "roaming",
            Self::Searching => "searching",
            Self::Denied => "denied",
            Self::Off => "off",
        }
    }
}

/// The strongest cellular signal, in Android's levels from 0 (none) up.
pub const MAX_SIGNAL_STRENGTH: u8 = 4;

/// The highest speed an emulated network link accepts, in kilobits per second.
pub const MAX_NETWORK_KBPS: f64 = 10_000_000.0;
/// The longest latency an emulated network link accepts, in milliseconds.
pub const MAX_NETWORK_LATENCY_MS: u32 = 10_000;

/// How fast an Android emulator's own network link carries all of its traffic, in kilobits per
/// second. 0 means no limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetworkSpeed {
    pub upload_kbps: f64,
    pub download_kbps: f64,
}

impl NetworkSpeed {
    pub const fn new(upload_kbps: f64, download_kbps: f64) -> Self {
        Self {
            upload_kbps,
            download_kbps,
        }
    }

    /// The emulator's named speeds, slowest first, with their upload and download in kbps.
    /// `full` is no limit.
    pub const PRESETS: [(&'static str, Self); 9] = [
        ("gsm", Self::new(14.4, 14.4)),
        ("hscsd", Self::new(14.4, 57.6)),
        ("gprs", Self::new(28.8, 57.6)),
        ("umts", Self::new(384.0, 384.0)),
        ("edge", Self::new(473.6, 473.6)),
        ("hsdpa", Self::new(5760.0, 13980.0)),
        ("lte", Self::new(58000.0, 173000.0)),
        ("evdo", Self::new(75000.0, 280000.0)),
        ("full", Self::new(0.0, 0.0)),
    ];

    pub fn preset_names() -> Vec<&'static str> {
        Self::PRESETS.iter().map(|(name, _)| *name).collect()
    }

    /// A preset by name; `5g` is the emulator's other name for no limit.
    pub fn preset(name: &str) -> Option<Self> {
        let name = if name == "5g" { "full" } else { name };
        Self::PRESETS
            .iter()
            .find(|(preset, _)| *preset == name)
            .map(|(_, speed)| *speed)
    }

    /// The preset these speeds match, if any.
    pub fn preset_name(&self) -> Option<&'static str> {
        Self::PRESETS
            .iter()
            .find(|(_, speed)| {
                (speed.upload_kbps - self.upload_kbps).abs() < 0.05
                    && (speed.download_kbps - self.download_kbps).abs() < 0.05
            })
            .map(|(name, _)| *name)
    }

    /// Each speed is 0 (no limit) or from 1 kbps up to [`MAX_NETWORK_KBPS`].
    pub fn is_valid(&self) -> bool {
        let ok = |kbps: f64| kbps == 0.0 || (1.0..=MAX_NETWORK_KBPS).contains(&kbps);
        ok(self.upload_kbps) && ok(self.download_kbps)
    }

    /// `lte`, `500 kbps` when both ways are the same, or `1000:500 kbps` (upload:download).
    pub fn describe(&self) -> String {
        if let Some(name) = self.preset_name() {
            return name.into();
        }
        if self.upload_kbps == self.download_kbps {
            format!("{} kbps", kbps(self.upload_kbps))
        } else {
            format!(
                "{}:{} kbps",
                kbps(self.upload_kbps),
                kbps(self.download_kbps)
            )
        }
    }
}

fn kbps(value: f64) -> String {
    let text = format!("{value:.1}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The delay an Android emulator's own network link adds to all of its traffic: each packet
/// waits a time between the minimum and the maximum, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkLatency {
    pub minimum_ms: u32,
    pub maximum_ms: u32,
}

impl NetworkLatency {
    pub const fn new(minimum_ms: u32, maximum_ms: u32) -> Self {
        Self {
            minimum_ms,
            maximum_ms,
        }
    }

    /// The emulator's named latencies, shortest first. `none` adds no delay.
    pub const PRESETS: [(&'static str, Self); 4] = [
        ("none", Self::new(0, 0)),
        ("umts", Self::new(35, 200)),
        ("edge", Self::new(80, 400)),
        ("gsm", Self::new(150, 550)),
    ];

    pub fn preset_names() -> Vec<&'static str> {
        Self::PRESETS.iter().map(|(name, _)| *name).collect()
    }

    /// A preset by name, including the emulator's other names for the same delays (`gprs` is
    /// `umts`, `hscsd` is `edge`, and the faster networks add none).
    pub fn preset(name: &str) -> Option<Self> {
        let name = match name {
            "gprs" => "umts",
            "hscsd" => "edge",
            "hsdpa" | "lte" | "evdo" | "5g" => "none",
            other => other,
        };
        Self::PRESETS
            .iter()
            .find(|(preset, _)| *preset == name)
            .map(|(_, latency)| *latency)
    }

    pub fn preset_name(&self) -> Option<&'static str> {
        Self::PRESETS
            .iter()
            .find(|(_, latency)| latency == self)
            .map(|(name, _)| *name)
    }

    /// Both ends within [`MAX_NETWORK_LATENCY_MS`], the minimum no more than the maximum.
    pub fn is_valid(&self) -> bool {
        self.minimum_ms <= self.maximum_ms && self.maximum_ms <= MAX_NETWORK_LATENCY_MS
    }

    /// `gsm`, `250 ms`, or `100:300 ms` (minimum:maximum).
    pub fn describe(&self) -> String {
        if let Some(name) = self.preset_name() {
            return name.into();
        }
        if self.minimum_ms == self.maximum_ms {
            format!("{} ms", self.minimum_ms)
        } else {
            format!("{}:{} ms", self.minimum_ms, self.maximum_ms)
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
    /// An emulated battery's charge, 0 to 100 percent.
    BatteryLevel(u8),
    Charger(Charger),
    BatteryStatus(BatteryStatus),
    BatteryHealth(BatteryHealth),
    /// An Android emulator's own network link, which every connection goes through.
    NetworkSpeed(NetworkSpeed),
    NetworkLatency(NetworkLatency),
    /// An Android emulator's cellular radio, as data registers on it.
    CellularData(CellularState),
    CellularVoice(CellularState),
    /// An emulated signal strength, 0 to [`MAX_SIGNAL_STRENGTH`].
    SignalStrength(u8),
    /// Airplane mode, which takes an Android device off the network. It is the device's own
    /// setting and stays on through a restart.
    AirplaneMode(bool),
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
    /// `set_simulated_location` and `play_route`.
    SimulatedLocation,
}

impl SettingKey {
    pub const ALL: [Self; 22] = [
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
        Self::BatteryLevel,
        Self::Charger,
        Self::BatteryStatus,
        Self::BatteryHealth,
        Self::NetworkSpeed,
        Self::NetworkLatency,
        Self::CellularData,
        Self::CellularVoice,
        Self::SignalStrength,
        Self::AirplaneMode,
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
            Self::BatteryLevel => "battery_level",
            Self::Charger => "charger",
            Self::BatteryStatus => "battery_status",
            Self::BatteryHealth => "battery_health",
            Self::NetworkSpeed => "network_speed",
            Self::NetworkLatency => "network_latency",
            Self::CellularData => "cellular_data",
            Self::CellularVoice => "cellular_voice",
            Self::SignalStrength => "signal_strength",
            Self::AirplaneMode => "airplane_mode",
            Self::SimulatedLocation => "location",
        }
    }

    /// The emulated battery, network link and cellular radio, which only an Android emulator has.
    pub const EMULATOR_ONLY: [Self; 9] = [
        Self::BatteryLevel,
        Self::Charger,
        Self::BatteryStatus,
        Self::BatteryHealth,
        Self::NetworkSpeed,
        Self::NetworkLatency,
        Self::CellularData,
        Self::CellularVoice,
        Self::SignalStrength,
    ];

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
            Self::BatteryLevel(_) => SettingKey::BatteryLevel,
            Self::Charger(_) => SettingKey::Charger,
            Self::BatteryStatus(_) => SettingKey::BatteryStatus,
            Self::BatteryHealth(_) => SettingKey::BatteryHealth,
            Self::NetworkSpeed(_) => SettingKey::NetworkSpeed,
            Self::NetworkLatency(_) => SettingKey::NetworkLatency,
            Self::CellularData(_) => SettingKey::CellularData,
            Self::CellularVoice(_) => SettingKey::CellularVoice,
            Self::SignalStrength(_) => SettingKey::SignalStrength,
            Self::AirplaneMode(_) => SettingKey::AirplaneMode,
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
            | Self::SlowAnimations(on)
            | Self::AirplaneMode(on) => on_off(*on),
            Self::LiquidGlass(value) | Self::Volume(value) => fraction(*value),
            Self::BatteryLevel(level) => percent(*level),
            Self::Charger(value) => value.as_str().into(),
            Self::BatteryStatus(value) => value.as_str().into(),
            Self::BatteryHealth(value) => value.as_str().into(),
            Self::NetworkSpeed(speed) => speed.describe(),
            Self::NetworkLatency(latency) => latency.describe(),
            Self::CellularData(value) | Self::CellularVoice(value) => value.as_str().into(),
            Self::SignalStrength(level) => level.to_string(),
        }
    }
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

fn percent(level: u8) -> String {
    format!("{level}%")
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
    /// An emulated battery's charge in percent.
    pub battery_level: Option<u8>,
    pub charger: Option<Charger>,
    pub battery_status: Option<BatteryStatus>,
    pub battery_health: Option<BatteryHealth>,
    pub network_speed: Option<NetworkSpeed>,
    pub network_latency: Option<NetworkLatency>,
    pub cellular_data: Option<CellularState>,
    pub cellular_voice: Option<CellularState>,
    /// The signal level the device shows, 0 to 4.
    pub signal_strength: Option<u8>,
    pub airplane_mode: Option<bool>,
    /// Wi-Fi is connected although airplane mode is on: Android lets a person turn it back on,
    /// and remembers that, so the device is still on the network.
    pub wifi_on_in_airplane_mode: bool,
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
            SettingKey::BatteryLevel => self.battery_level.map(percent),
            SettingKey::Charger => self.charger.map(|v| v.as_str().into()),
            SettingKey::BatteryStatus => self.battery_status.map(|v| v.as_str().into()),
            SettingKey::BatteryHealth => self.battery_health.map(|v| v.as_str().into()),
            SettingKey::NetworkSpeed => self.network_speed.map(|v| v.describe()),
            SettingKey::NetworkLatency => self.network_latency.map(|v| v.describe()),
            SettingKey::CellularData => self.cellular_data.map(|v| v.as_str().into()),
            SettingKey::CellularVoice => self.cellular_voice.map(|v| v.as_str().into()),
            SettingKey::SignalStrength => self.signal_strength.map(|v| v.to_string()),
            SettingKey::AirplaneMode => self.airplane_mode.map(on_off),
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
    fn network_speeds_and_latencies_read_as_presets_when_they_match() {
        assert_eq!(NetworkSpeed::new(58000.0, 173000.0).describe(), "lte");
        assert_eq!(NetworkSpeed::new(0.0, 0.0).describe(), "full");
        assert_eq!(
            NetworkSpeed::preset("5g"),
            Some(NetworkSpeed::new(0.0, 0.0))
        );
        assert_eq!(NetworkSpeed::new(500.0, 500.0).describe(), "500 kbps");
        assert_eq!(NetworkSpeed::new(1000.0, 12.5).describe(), "1000:12.5 kbps");
        assert!(NetworkSpeed::new(0.0, 1.0).is_valid());
        assert!(!NetworkSpeed::new(0.5, 100.0).is_valid());
        assert!(!NetworkSpeed::new(100.0, 10_000_001.0).is_valid());
        assert!(!NetworkSpeed::new(f64::NAN, 100.0).is_valid());

        assert_eq!(NetworkLatency::new(150, 550).describe(), "gsm");
        assert_eq!(
            NetworkLatency::preset("gprs"),
            Some(NetworkLatency::new(35, 200))
        );
        assert_eq!(
            NetworkLatency::preset("lte"),
            Some(NetworkLatency::new(0, 0))
        );
        assert_eq!(NetworkLatency::new(250, 250).describe(), "250 ms");
        assert_eq!(NetworkLatency::new(100, 300).describe(), "100:300 ms");
        assert!(!NetworkLatency::new(300, 100).is_valid());
        assert!(!NetworkLatency::new(0, 10_001).is_valid());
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
