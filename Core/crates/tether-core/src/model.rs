//! The device model, mirroring `TetherCore`'s Swift types.
//!
//! Coordinates are display points with the origin at the top-left of the screen in its native
//! orientation, the same space the Swift `DeviceSession` uses.

use std::fmt;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

// MARK: Devices

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Simulator,
    Emulator,
    Physical,
}

impl DeviceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Simulator => "simulator",
            Self::Emulator => "emulator",
            Self::Physical => "physical",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DevicePlatform {
    Ios,
    IpadOs,
    WatchOs,
    TvOs,
    VisionOs,
    Android,
}

impl DevicePlatform {
    /// The spelling Apple and the Swift model use, e.g. "iOS".
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "iOS",
            Self::IpadOs => "iPadOS",
            Self::WatchOs => "watchOS",
            Self::TvOs => "tvOS",
            Self::VisionOs => "visionOS",
            Self::Android => "android",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceState {
    Shutdown,
    Booting,
    /// Running and usable. For a physical device: connected, trusted and unlocked enough to talk to.
    Booted,
    ShuttingDown,
    /// Known but not usable right now. `DeviceDescriptor::unavailability_reason` says why.
    Unavailable,
}

impl DeviceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shutdown => "shutdown",
            Self::Booting => "booting",
            Self::Booted => "booted",
            Self::ShuttingDown => "shuttingDown",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceDescriptor {
    /// Stable identifier within its backend, e.g. a simulator UDID.
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub platform: DevicePlatform,
    /// Version string as the platform reports it, e.g. "26.3".
    pub os_version: String,
    /// Marketing model name, e.g. "iPhone 17 Pro".
    pub model_name: String,
    pub model_identifier: Option<String>,
    pub state: DeviceState,
    /// Id of the backend that owns this device.
    pub backend_id: String,
    /// Short, user-facing reason when `state` is `Unavailable`.
    pub unavailability_reason: Option<String>,
    /// How an Apple simulator runs: slim or full, and whether its runtime has a shared cache.
    /// Left at its default for every other device.
    pub simulator: SimulatorDetails,
}

/// Whether a simulator runtime's system libraries come from a dyld shared cache on this Mac.
/// Without one, every process in the simulator loads its own copy of each library, so the
/// simulator uses several times the memory and starts more slowly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SharedCacheStatus {
    /// The runtime has a cache, inside the runtime or built on this Mac.
    Present,
    /// The runtime has no cache, and this Mac could build one (`build_shared_cache`).
    Missing,
    /// The cache was built after the running simulator started, so it uses the cache only once
    /// it restarts. Said of a running simulator only.
    RestartNeeded,
}

impl SharedCacheStatus {
    /// The word `list_devices` and `list_simulator_runtimes` use in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Missing => "missing",
            Self::RestartNeeded => "restart_needed",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        [Self::Present, Self::Missing, Self::RestartNeeded]
            .into_iter()
            .find(|status| status.as_str() == word)
    }
}

/// What an Apple simulator's host knows about how it runs. Every field keeps its default for a
/// real device or an Android emulator.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SimulatorDetails {
    /// Running without the background services testing rarely needs (a slim boot).
    pub is_slim: bool,
    /// Whether Tether can start this simulator slim: the host decides by its runtime, so no
    /// other part of Tether repeats the rule.
    pub can_start_slim: bool,
    /// The service tier a fleet run started it with ("stock", "lean" or "slim"), while it runs.
    pub service_tier: Option<String>,
    /// With a service tier: the features it kept on, such as "location".
    pub kept_features: Vec<String>,
    /// Whether its runtime has a shared cache; `None` when that is not known.
    pub shared_cache: Option<SharedCacheStatus>,
    /// Its runtime's identifier, such as `com.apple.CoreSimulator.SimRuntime.iOS-26-3`.
    pub runtime: Option<String>,
    /// A build of its runtime's shared cache is running on this Mac, whoever started it.
    pub building: bool,
}

/// One installed simulator runtime image and whether it has a shared cache on this Mac
/// (`list_simulator_runtimes`). One identifier may have several images, each with its own build.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SimulatorRuntimeCache {
    /// Such as `com.apple.CoreSimulator.SimRuntime.iOS-26-3`.
    pub id: String,
    /// Such as "iOS 26.3".
    pub name: String,
    pub platform: DevicePlatform,
    /// Such as "26.3".
    pub version: String,
    /// The runtime's build, such as "23D8133".
    pub build: String,
    /// `Present` or `Missing`; `None` when it cannot be told.
    pub status: Option<SharedCacheStatus>,
    /// A build of this runtime's cache is under way.
    pub building: bool,
}

impl DeviceDescriptor {
    /// The reason a real device lists while this Mac does not trust it. The Swift model words it
    /// the same (`DeviceDescriptor.notPairedReason`), and both sides test that they agree.
    pub const NOT_PAIRED_REASON: &'static str =
        "Not paired with this Mac: connect it with a cable, unlock it and tap Trust.";

    pub fn is_booted(&self) -> bool {
        self.state == DeviceState::Booted
    }

    /// A real device that is not paired with this Mac (it needs a cable and Trust).
    pub fn is_not_paired(&self) -> bool {
        self.kind == DeviceKind::Physical
            && self.unavailability_reason.as_deref() == Some(Self::NOT_PAIRED_REASON)
    }
}

/// A kind of device `create_simulator` can make on this Mac: one of `simctl`'s device types, such
/// as the iPhone 17 Pro, or one of Tether's Android device profiles, such as the Pixel 9.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SimulatorModel {
    /// The device type's identifier, such as `com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro`,
    /// or an Android profile's, such as `pixel-9`.
    pub id: String,
    /// Its name, such as "iPhone 17 Pro" or "Pixel 9".
    pub name: String,
    /// The family it belongs to: iPhones are iOS, iPads iPadOS, Android profiles Android.
    pub platform: DevicePlatform,
    /// The screen an Android profile has, such as "1080 × 2424, 420 dpi"; `None` for Apple's.
    pub hardware: Option<String>,
    /// The identifiers of the installed runtimes that can run it, newest first. Never empty: a
    /// device type no installed runtime runs cannot be created and is left out.
    pub runtime_ids: Vec<String>,
}

/// An installed simulator OS, such as iOS 27.0, or an installed Android system image, whose id is
/// its folder under the Android SDK (`system-images/android-36/google_apis/arm64-v8a/`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SimulatorRuntime {
    /// Such as `com.apple.CoreSimulator.SimRuntime.iOS-27-0`.
    pub id: String,
    /// Such as "iOS 27.0".
    pub name: String,
    pub platform: DevicePlatform,
    /// Such as "27.0" or "26.3.1".
    pub version: String,
}

/// What `create_simulator` can make on this Mac: the device types, each with the runtimes that
/// run it, and those runtimes, newest first. Android profiles and system images are in it when
/// the Mac has an Android SDK.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SimulatorCatalog {
    pub models: Vec<SimulatorModel>,
    pub runtimes: Vec<SimulatorRuntime>,
    /// Platforms the Mac could make devices for but cannot now, each with the reason: Android
    /// when the SDK is there but no system image this Mac runs is installed.
    pub unavailable: Vec<UnavailablePlatform>,
}

/// How an Android emulator starts: from the state it saved when it last stopped (quick), or
/// from the beginning every time (cold).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmulatorBootOption {
    Quick,
    Cold,
}

impl EmulatorBootOption {
    /// The word `edit_emulator` takes and answers with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Cold => "cold",
        }
    }
}

/// A stopped Android emulator's settings that `edit_emulator` reads and changes. The internal
/// storage is only read: growing it loses the emulator's recent data.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EmulatorConfiguration {
    pub name: String,
    pub memory_mb: u32,
    pub cores: u32,
    pub storage_mb: u32,
    pub boot: EmulatorBootOption,
}

/// A platform `create_simulator` cannot make devices for right now, and why.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnavailablePlatform {
    pub platform: DevicePlatform,
    /// A sentence saying what is missing and how to install it.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppInfo {
    pub bundle_id: String,
    pub name: String,
    pub version: Option<String>,
    /// True for apps that ship with the OS.
    pub is_system_app: bool,
    /// True for an app a developer installed, which the person is likely working on.
    pub is_developer_app: bool,
    /// True when the device can uninstall it, which some apps that ship with the OS allow too.
    pub is_removable: bool,
    /// Process identifier when the app is known to be running.
    pub process_id: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppLaunchOptions {
    pub arguments: Vec<String>,
    pub android_extras: Vec<String>,
    pub environment: Vec<(String, String)>,
    /// Quit a running instance first so the app starts fresh.
    pub terminate_running: bool,
}

/// What can go wrong talking to a device. The messages match the Swift `DeviceError`'s.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeviceError {
    #[error("No device matches \"{0}\".")]
    DeviceNotFound(String),
    #[error("\"{query}\" matches more than one device: {}. Use the device id.", matches.join(", "))]
    AmbiguousDevice { query: String, matches: Vec<String> },
    #[error("{}", no_device_message(booted))]
    NoDeviceSelected { booted: Vec<String> },
    #[error("{0} is not booted.")]
    NotBooted(String),
    /// The backend or device cannot do this. The value names the operation.
    #[error("This device does not support {0}.")]
    Unsupported(String),
    /// The backend cannot run at all, e.g. Xcode is not installed.
    #[error("{0}")]
    BackendUnavailable(String),
    #[error("Timed out waiting for {0}.")]
    TimedOut(String),
    #[error("{0}")]
    OperationFailed(String),
    /// The host gave up on the operation (its task was cancelled).
    #[error("Cancelled.")]
    Cancelled,
}

fn no_device_message(booted: &[String]) -> String {
    if booted.is_empty() {
        "No device is booted. Boot one first.".to_owned()
    } else {
        format!(
            "More than one device is booted ({}). Say which one.",
            booted.join(", ")
        )
    }
}

pub type DeviceResult<T> = Result<T, DeviceError>;

/// What a device that can tell by itself found when asked to hide its keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardDismissal {
    /// The keyboard was up and now is not.
    Hidden,
    /// No keyboard was showing, so nothing changed.
    NotShown,
}

/// What a session can do. Mirrors the Swift `DeviceCapabilities` option set bit for bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Capabilities(pub u32);

impl Capabilities {
    pub const DISPLAY: Self = Self(1 << 0);
    pub const TOUCH: Self = Self(1 << 1);
    pub const KEYBOARD: Self = Self(1 << 2);
    pub const HARDWARE_BUTTONS: Self = Self(1 << 3);
    pub const UI_TREE: Self = Self(1 << 4);
    pub const APPS: Self = Self(1 << 5);
    pub const OPEN_URL: Self = Self(1 << 6);
    /// Two or more fingers at once, which pinch needs.
    pub const MULTI_TOUCH: Self = Self(1 << 7);
    pub const SYSTEM_ACTIONS: Self = Self(1 << 8);
    pub const APP_DATA: Self = Self(1 << 9);
    pub const DIAGNOSTIC_REPORTS: Self = Self(1 << 10);
    pub const LOGS: Self = Self(1 << 11);
    pub const ROTATION: Self = Self(1 << 12);
    pub const SETTINGS: Self = Self(1 << 13);
    pub const LOCATION: Self = Self(1 << 14);
    /// The device folds and has more than one built-in display (iPhone Duo); `posture_state`
    /// works.
    pub const FOLDABLE: Self = Self(1 << 15);
    /// `rotate_crown` works (Apple Watch).
    pub const DIGITAL_CROWN: Self = Self(1 << 16);
    /// `press_button(Action)` works (Apple Watch Ultra).
    pub const ACTION_BUTTON: Self = Self(1 << 17);
    /// An Android emulator with a reachable console.
    pub const EMULATOR_EVENTS: Self = Self(1 << 18);
    /// A running simulator passed the macOS sandbox check for this boot. A powered-off
    /// simulator or a blueprint requires the check before use. Network access remains.
    pub const SANDBOXED: Self = Self(1 << 19);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Capabilities {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

// MARK: Geometry

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyboardLayout {
    pub screen: Size,
    pub keyboard: Option<Rect>,
    pub action: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub fn center(&self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Same rule as `CGRect.contains(_:)`: the minimum edges are inside, the maximum ones are not.
    pub fn contains(&self, point: Point) -> bool {
        let (min_x, max_x) = ordered(self.x, self.x + self.width);
        let (min_y, max_y) = ordered(self.y, self.y + self.height);
        point.x >= min_x && point.x < max_x && point.y >= min_y && point.y < max_y
    }
}

fn ordered(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Geometry of a device display: framebuffer pixels and pixels per point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayInfo {
    pub pixel_width: f64,
    pub pixel_height: f64,
    pub scale: f64,
}

impl DisplayInfo {
    pub fn point_size(&self) -> Size {
        Size::new(
            self.pixel_width / self.scale,
            self.pixel_height / self.scale,
        )
    }
}

// MARK: Posture

/// How a foldable device is folded. Mirrors the Swift `DevicePosture`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DevicePosture {
    /// The cover display is lit.
    Closed,
    /// The "book" pose: the inner display is lit and apps may lay out around the hinge.
    HalfOpen,
    Open,
    /// The device did not say, or it is between poses.
    Unknown,
}

impl DevicePosture {
    /// The name agents read, e.g. "half_open".
    pub fn tool_name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::HalfOpen => "half_open",
            Self::Open => "open",
            Self::Unknown => "unknown",
        }
    }

    /// The posture an agent names, ignoring case; "half-open" and "partially_open" read as
    /// `HalfOpen`. `Unknown` is never a request.
    pub fn from_request(word: &str) -> Option<Self> {
        match word.trim().to_lowercase().replace(['-', ' '], "_").as_str() {
            "closed" | "close" => Some(Self::Closed),
            "half_open" | "partially_open" => Some(Self::HalfOpen),
            "open" | "flat" => Some(Self::Open),
            _ => None,
        }
    }

    /// The hinge angle Xcode's presets use for this posture: closed 0°, partially open 130°,
    /// open 180°.
    pub fn preset_angle(self) -> Option<f64> {
        match self {
            Self::Closed => Some(0.0),
            Self::HalfOpen => Some(130.0),
            Self::Open => Some(HINGE_MAX_DEGREES),
            Self::Unknown => None,
        }
    }

    /// The posture a hinge angle reads as: closed up to 5°, open from 175°.
    pub fn for_hinge_angle(degrees: f64) -> Self {
        if degrees <= 5.0 {
            Self::Closed
        } else if degrees >= 175.0 {
            Self::Open
        } else {
            Self::HalfOpen
        }
    }
}

/// The hinge opens from 0° (closed) to 180° (flat).
pub const HINGE_MAX_DEGREES: f64 = 180.0;

/// What an agent or the toolbar asks a foldable to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FoldRequest {
    Posture(DevicePosture),
    /// Degrees from 0 (closed) to `HINGE_MAX_DEGREES` (flat).
    HingeAngle(f64),
}

/// The display a foldable shows now.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveDisplay {
    /// The backend's identifier for the display (a simulator screen ID).
    pub id: i64,
    /// A short name for people, such as "Cover" or "Inner".
    pub name: String,
    pub info: DisplayInfo,
}

/// What a foldable session knows about its posture.
#[derive(Debug, Clone, PartialEq)]
pub struct PostureState {
    pub posture: DevicePosture,
    /// Postures the backend could set; empty means read-only.
    pub settable: Vec<DevicePosture>,
    /// Why the posture cannot be set, when `settable` is empty.
    pub unsupported_reason: Option<String>,
    /// The display shown now, when the backend knows it.
    pub display: Option<ActiveDisplay>,
    /// The hinge angle in degrees (0 closed, 180 flat), when the backend knows it.
    pub hinge_angle: Option<f64>,
    /// Whether any angle from 0 to 180 can be set, not only the postures in `settable`.
    pub angle_settable: bool,
}

// MARK: Input

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchPhase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

/// One finger in a multi-touch update. `finger` is 0 for the first finger, 1 for the second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchPoint {
    pub finger: u8,
    pub phase: TouchPhase,
    pub location: Point,
}

impl TouchPoint {
    pub const fn new(finger: u8, phase: TouchPhase, location: Point) -> Self {
        Self {
            finger,
            phase,
            location,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyPhase {
    Down,
    Up,
}

/// A key on a USB HID keyboard (usage page 0x07). The value is the usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HidKey(pub u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyModifiers(pub u8);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CONTROL: Self = Self(1 << 1);
    pub const OPTION: Self = Self(1 << 2);
    pub const COMMAND: Self = Self(1 << 3);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// The modifier keys to hold, in the same stable press order as Swift.
    pub fn keys(self) -> Vec<HidKey> {
        let mut keys = Vec::new();
        if self.contains(Self::CONTROL) {
            keys.push(HidKey::LEFT_CONTROL);
        }
        if self.contains(Self::OPTION) {
            keys.push(HidKey::LEFT_OPTION);
        }
        if self.contains(Self::SHIFT) {
            keys.push(HidKey::LEFT_SHIFT);
        }
        if self.contains(Self::COMMAND) {
            keys.push(HidKey::LEFT_COMMAND);
        }
        keys
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Keystroke {
    pub key: HidKey,
    pub modifiers: KeyModifiers,
}

impl Keystroke {
    pub const fn new(key: HidKey, modifiers: KeyModifiers) -> Self {
        Self { key, modifiers }
    }

    pub const fn plain(key: HidKey) -> Self {
        Self {
            key,
            modifiers: KeyModifiers::NONE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HardwareButton {
    /// The Home button; on Apple Watch, a press of the Digital Crown.
    Home,
    /// The side or top button that locks the device.
    Lock,
    VolumeUp,
    VolumeDown,
    Siri,
    AppSwitcher,
    /// Apple Watch side button: Control Center on a press, the power-off sheet when held.
    Side,
    /// Apple Watch Ultra Action button.
    Action,
}

impl HardwareButton {
    /// The Swift raw value, used in "This device does not support the … button."
    pub fn raw_name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Lock => "lock",
            Self::VolumeUp => "volumeUp",
            Self::VolumeDown => "volumeDown",
            Self::Siri => "siri",
            Self::AppSwitcher => "appSwitcher",
            Self::Side => "side",
            Self::Action => "action",
        }
    }
}

/// Something that reaches an Android emulator from outside, through its console: a call, a text
/// message or a finger on its fingerprint sensor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmulatorEvent {
    /// A call from `number` starts ringing.
    IncomingCall { number: String },
    /// The call from `number` ends.
    EndCall { number: String },
    /// A text message from `number` arrives.
    IncomingSms { number: String, text: String },
    /// A finger, numbered from 1, rests on the fingerprint sensor and lifts again.
    FingerprintTouch { finger: u8 },
}

impl EmulatorEvent {
    /// What a device that cannot take this event lacks, for the "does not support" message.
    pub fn unsupported_feature(&self) -> &'static str {
        match self {
            Self::FingerprintTouch { .. } => {
                "touching a fingerprint sensor, which only an Android emulator allows"
            }
            _ => "incoming calls and messages, which only an Android emulator takes",
        }
    }
}

/// Something the system does that is not a hardware button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemAction {
    ControlCenter,
    NotificationCenter,
    Spotlight,
    Shake,
    /// Flips the ring/silent setting.
    ToggleMute,
}

impl SystemAction {
    pub const ALL: [Self; 5] = [
        Self::ControlCenter,
        Self::NotificationCenter,
        Self::Spotlight,
        Self::Shake,
        Self::ToggleMute,
    ];

    /// The name agents use, e.g. "control_center".
    pub fn tool_name(self) -> &'static str {
        match self {
            Self::ControlCenter => "control_center",
            Self::NotificationCenter => "notification_center",
            Self::Spotlight => "spotlight",
            Self::Shake => "shake",
            Self::ToggleMute => "toggle_mute",
        }
    }

    /// The Swift raw value, e.g. "controlCenter".
    pub fn raw_name(self) -> &'static str {
        match self {
            Self::ControlCenter => "controlCenter",
            Self::NotificationCenter => "notificationCenter",
            Self::Spotlight => "spotlight",
            Self::Shake => "shake",
            Self::ToggleMute => "toggleMute",
        }
    }

    /// For people: "Control Center".
    pub fn display_name(self) -> &'static str {
        match self {
            Self::ControlCenter => "Control Center",
            Self::NotificationCenter => "Notification Center",
            Self::Spotlight => "Spotlight",
            Self::Shake => "a shake",
            Self::ToggleMute => "the ring/silent switch",
        }
    }
}

// MARK: UI tree

/// One node of a device's accessibility tree.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UiElement {
    /// Platform role without a vendor prefix, e.g. "Button", "StaticText", "Application".
    pub role: String,
    pub label: Option<String>,
    pub value: Option<String>,
    /// Developer-assigned accessibility identifier.
    pub identifier: Option<String>,
    pub hint: Option<String>,
    /// Frame in display points, origin top-left.
    pub frame: Rect,
    pub is_enabled: bool,
    /// Extra platform traits worth showing an agent, e.g. "selected", "header".
    pub traits: Vec<String>,
    pub children: Vec<UiElement>,
}

impl UiElement {
    pub fn new(role: impl Into<String>, frame: Rect) -> Self {
        Self {
            role: role.into(),
            frame,
            is_enabled: true,
            ..Self::default()
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn identifier(mut self, identifier: impl Into<String>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }

    pub fn disabled(mut self) -> Self {
        self.is_enabled = false;
        self
    }

    pub fn traits(mut self, traits: &[&str]) -> Self {
        self.traits = traits.iter().map(|t| (*t).to_owned()).collect();
        self
    }

    pub fn children(mut self, children: Vec<UiElement>) -> Self {
        self.children = children;
        self
    }

    pub fn center(&self) -> Point {
        self.frame.center()
    }

    /// Where a tap acts on the element: its centre, except for a switch that spans a whole row
    /// (a SwiftUI `Toggle` reports the row as the switch), where only a tap on the switch itself,
    /// at the row's trailing end, flips it. Left-to-right layouts only: in a right-to-left one
    /// the switch is at the other end and the point lands on the row's text.
    pub fn tap_point(&self) -> Point {
        const SWITCH_WIDTH: f64 = 120.0;
        const SWITCH_CENTRE_FROM_END: f64 = 45.0;
        let is_switch = self.traits.iter().any(|t| t == "switch");
        if is_switch && self.frame.width > SWITCH_WIDTH {
            Point::new(
                self.frame.x + self.frame.width - SWITCH_CENTRE_FROM_END,
                self.frame.y + self.frame.height / 2.0,
            )
        } else {
            self.center()
        }
    }

    /// This element followed by all descendants, depth first.
    pub fn flattened(&self) -> Vec<&UiElement> {
        let mut result = Vec::new();
        let mut stack = vec![self];
        while let Some(element) = stack.pop() {
            result.push(element);
            stack.extend(element.children.iter().rev());
        }
        result
    }
}

// MARK: Screenshots

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ImageFormat {
    Png,
    /// `quality` runs from 0 (smallest) to 1 (best).
    Jpeg {
        quality: f64,
    },
}

impl ImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg { .. } => "image/jpeg",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageResolution {
    /// Every framebuffer pixel.
    Native,
    /// One image pixel per display point.
    Points,
}

/// What `DeviceSession::screenshot` should produce.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenshotRequest {
    pub format: ImageFormat,
    pub resolution: ImageResolution,
    /// Clockwise quarter turns (0–3) to apply to the native picture before encoding, so the
    /// image comes back upright. The tool layer computes it from the session's orientation.
    pub quarter_turns: u8,
    /// The longest side the image may have, in pixels, after `resolution` is applied: a larger
    /// image is scaled down to it, keeping its shape (a live view asks for no more than it can
    /// show). `None`: no limit.
    pub max_long_edge: Option<u32>,
}

impl ScreenshotRequest {
    pub const fn new(format: ImageFormat, resolution: ImageResolution) -> Self {
        Self {
            format,
            resolution,
            quarter_turns: 0,
            max_long_edge: None,
        }
    }

    /// The same request, scaled down to at most `max_long_edge` pixels on its longest side.
    pub const fn limited(mut self, max_long_edge: Option<u32>) -> Self {
        self.max_long_edge = max_long_edge;
        self
    }
}

/// A screenshot already encoded by the host (on Apple platforms with ImageIO).
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedScreenshot {
    pub data: Vec<u8>,
    pub format: ImageFormat,
    /// Size of the encoded image.
    pub image_width: u32,
    pub image_height: u32,
    /// The screen in points as the image shows it (after any turn), and pixels per point at
    /// native resolution.
    pub point_size: Size,
    pub scale: f64,
}

impl EncodedScreenshot {
    pub fn native_pixel_size(&self) -> (u32, u32) {
        (
            (self.point_size.width * self.scale).round() as u32,
            (self.point_size.height * self.scale).round() as u32,
        )
    }
}

// MARK: Diagnostics

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportKind {
    Crash,
    /// The app stopped responding.
    Hang,
    /// Anything else the system wrote: resource limits, jetsam, analytics.
    Diagnostic,
}

impl ReportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crash => "crash",
            Self::Hang => "hang",
            Self::Diagnostic => "diagnostic",
        }
    }
}

/// A crash report or other diagnostic file a device produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticReport {
    pub id: String,
    pub kind: ReportKind,
    pub name: String,
    pub process_name: String,
    pub bundle_id: Option<String>,
    /// A file modification time or parser fallback cannot prove session membership.
    pub date_is_estimated: bool,
    pub date: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LogLevel {
    Debug,
    Info,
    /// The system's default level.
    Notice,
    Error,
    Fault,
}

impl LogLevel {
    pub const ALL: [Self; 5] = [
        Self::Debug,
        Self::Info,
        Self::Notice,
        Self::Error,
        Self::Fault,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Notice => "notice",
            Self::Error => "error",
            Self::Fault => "fault",
        }
    }
}

/// One line of a device's system log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// A file modification time or parser fallback cannot prove session membership.
    pub date_is_estimated: bool,
    pub date: SystemTime,
    pub level: LogLevel,
    pub process: String,
    pub process_id: Option<i32>,
    pub subsystem: Option<String>,
    pub category: Option<String>,
    pub message: String,
}

/// Which log lines to deliver. Empty fields match everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFilter {
    pub process: Option<String>,
    pub subsystem: Option<String>,
    /// Case-insensitive text the message must contain.
    pub message_contains: Option<String>,
    pub minimum_level: LogLevel,
}

impl Default for LogFilter {
    fn default() -> Self {
        Self {
            process: None,
            subsystem: None,
            message_contains: None,
            minimum_level: LogLevel::Notice,
        }
    }
}

impl LogFilter {
    pub fn matches(&self, entry: &LogEntry) -> bool {
        if entry.level < self.minimum_level {
            return false;
        }
        if let Some(process) = &self.process
            && &entry.process != process
        {
            return false;
        }
        if let Some(subsystem) = &self.subsystem
            && entry.subsystem.as_ref() != Some(subsystem)
        {
            return false;
        }
        if let Some(text) = &self.message_contains
            && !text.is_empty()
            && !entry.message.to_lowercase().contains(&text.to_lowercase())
        {
            return false;
        }
        true
    }
}

// MARK: Recording

/// A screen recording in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub device_id: String,
    /// Where the movie is being written.
    pub path: String,
    pub started_at: SystemTime,
}

impl fmt::Display for DeviceDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.id)
    }
}

/// Validated device services dispatched to an optional platform implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceUtility {
    Setting {
        action: String,
        value: Option<String>,
        bundle_id: Option<String>,
    },
    SplitView {
        action: String,
    },
    Media {
        back: Option<String>,
        front: Option<String>,
        audio: Option<String>,
        bundle_id: Option<String>,
        stop: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bits Swift's `DeviceCapabilities` uses; the FFI passes the raw value through.
    #[test]
    fn capability_bits_match_swift() {
        assert_eq!(Capabilities::LOCATION.0, 1 << 14);
        assert_eq!(Capabilities::FOLDABLE.0, 1 << 15);
        assert_eq!(Capabilities::DIGITAL_CROWN.0, 1 << 16);
        assert_eq!(Capabilities::ACTION_BUTTON.0, 1 << 17);
    }

    #[test]
    fn watch_buttons_use_the_swift_raw_names() {
        assert_eq!(HardwareButton::Side.raw_name(), "side");
        assert_eq!(HardwareButton::Action.raw_name(), "action");
    }

    #[test]
    fn postures_read_as_agents_write_them() {
        let names: Vec<&str> = [
            DevicePosture::Closed,
            DevicePosture::HalfOpen,
            DevicePosture::Open,
            DevicePosture::Unknown,
        ]
        .iter()
        .map(|p| p.tool_name())
        .collect();
        assert_eq!(names, ["closed", "half_open", "open", "unknown"]);
    }

    #[test]
    fn fold_requests_read_postures_and_angles() {
        assert_eq!(
            DevicePosture::from_request("Closed"),
            Some(DevicePosture::Closed)
        );
        assert_eq!(
            DevicePosture::from_request("half-open"),
            Some(DevicePosture::HalfOpen)
        );
        assert_eq!(
            DevicePosture::from_request("Partially Open"),
            Some(DevicePosture::HalfOpen)
        );
        assert_eq!(
            DevicePosture::from_request(" open "),
            Some(DevicePosture::Open)
        );
        assert_eq!(DevicePosture::from_request("unknown"), None);
        assert_eq!(DevicePosture::HalfOpen.preset_angle(), Some(130.0));
        assert_eq!(DevicePosture::Unknown.preset_angle(), None);
        for (angle, posture) in [
            (0.0, DevicePosture::Closed),
            (5.0, DevicePosture::Closed),
            (45.0, DevicePosture::HalfOpen),
            (130.0, DevicePosture::HalfOpen),
            (175.0, DevicePosture::Open),
            (180.0, DevicePosture::Open),
        ] {
            assert_eq!(DevicePosture::for_hinge_angle(angle), posture, "{angle}");
        }
    }

    #[test]
    fn only_a_real_device_with_the_pairing_reason_is_not_paired() {
        let device = |kind, reason: Option<&str>| DeviceDescriptor {
            id: "D".into(),
            name: "Device".into(),
            kind,
            platform: DevicePlatform::Ios,
            os_version: "27.1".into(),
            model_name: "iPhone".into(),
            model_identifier: None,
            state: DeviceState::Unavailable,
            backend_id: "test".into(),
            unavailability_reason: reason.map(Into::into),
            simulator: Default::default(),
        };
        let not_paired = Some(DeviceDescriptor::NOT_PAIRED_REASON);
        assert!(device(DeviceKind::Physical, not_paired).is_not_paired());
        assert!(!device(DeviceKind::Physical, Some("Locked")).is_not_paired());
        assert!(!device(DeviceKind::Physical, None).is_not_paired());
        assert!(!device(DeviceKind::Simulator, not_paired).is_not_paired());
        // The sentence names the fix.
        assert!(DeviceDescriptor::NOT_PAIRED_REASON.contains("cable"));
        assert!(DeviceDescriptor::NOT_PAIRED_REASON.contains("Trust"));
    }
}
