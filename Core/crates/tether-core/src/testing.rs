//! An in-memory backend for tests, mirroring `TetherCoreTesting`'s `FakeBackend`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;

use crate::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use crate::app_files::{AppContainer, AppFileEntry, FileKind};
use crate::camera::{CameraFeedReport, CameraSource};
use crate::device::{DeviceBackend, DeviceSession, RunningDevice, TypingRoute};
use crate::keyboard::keystrokes_for;
use crate::locale::{DeviceLocale, LocaleChange};
use crate::model::*;
use crate::orientation::DeviceOrientation;
use crate::settings::*;
use crate::user_defaults::{DefaultsDomain, DomainContents, DomainKind};

/// A clock for synchronous switch polling, scoped to the test on this thread.
/// Reads and taps take no time unless the fake device advances the clock.
pub mod switch_clock {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    thread_local! {
        static TIME: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    pub fn paused<T>(run: impl FnOnce() -> T) -> T {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                TIME.set(None);
            }
        }

        assert!(TIME.get().is_none());
        TIME.set(Some(Instant::now()));
        let _reset = Reset;
        run()
    }

    pub fn advance(duration: Duration) {
        TIME.set(Some(
            TIME.get().expect("pause the switch clock first") + duration,
        ));
    }

    pub(crate) fn now() -> Instant {
        TIME.get().unwrap_or_else(Instant::now)
    }

    pub(crate) fn sleep(duration: Duration) {
        if TIME.get().is_some() {
            advance(duration);
        } else {
            std::thread::sleep(duration);
        }
    }
}

/// A 1×1 PNG. The fake reports the sizes a real screenshot would have.
pub const TINY_PNG: [u8; 68] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0x7A, 0x5E, 0xAB, 0x3F, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

/// The sample `.ips` crash report (same as the Swift fake's).
pub const SAMPLE_CRASH_REPORT: &str = concat!(
    r#"{"app_name":"NotesDemo","timestamp":"2026-12-03 10:15:00.00 +0800","app_version":"1.2","bundleID":"com.example.Notes","bug_type":"309","os_version":"iPhone OS 26.3 (23D127)","name":"NotesDemo"}"#,
    "\n",
    r#"{"procName":"NotesDemo","bundleInfo":{"CFBundleIdentifier":"com.example.Notes","CFBundleShortVersionString":"1.2"},"exception":{"type":"EXC_BREAKPOINT","signal":"SIGTRAP","codes":"0x0000000000000001, 0x0000000100a3c2f4"},"termination":{"indicator":"Trace/BPT trap: 5"},"faultingThread":0,"threads":[{"triggered":true,"queue":"com.apple.main-thread","frames":[{"imageIndex":0,"symbol":"NoteStore.load(id:)","symbolLocation":212,"sourceFile":"NoteStore.swift","sourceLine":42},{"imageIndex":0,"symbol":"NoteListView.body.getter","symbolLocation":96,"sourceFile":"NoteListView.swift","sourceLine":17},{"imageIndex":1,"symbol":"UIApplicationMain","symbolLocation":148}]}],"usedImages":[{"name":"NotesDemo","arch":"arm64"},{"name":"UIKitCore","arch":"arm64"}]}"#
);

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

pub fn sample_devices(backend_id: &str) -> Vec<DeviceDescriptor> {
    let device = |id: &str,
                  name: &str,
                  kind,
                  platform,
                  os: &str,
                  model: &str,
                  state,
                  reason: Option<&str>| DeviceDescriptor {
        id: id.into(),
        name: name.into(),
        kind,
        platform,
        os_version: os.into(),
        model_name: model.into(),
        model_identifier: None,
        state,
        backend_id: backend_id.into(),
        unavailability_reason: reason.map(Into::into),
        simulator: Default::default(),
    };
    vec![
        device(
            "FAKE-IPHONE",
            "Fake iPhone",
            DeviceKind::Simulator,
            DevicePlatform::Ios,
            "26.3",
            "iPhone 17",
            DeviceState::Booted,
            None,
        ),
        device(
            "FAKE-IPAD",
            "Fake iPad",
            DeviceKind::Simulator,
            DevicePlatform::IpadOs,
            "26.3",
            "iPad (A16)",
            DeviceState::Shutdown,
            None,
        ),
        device(
            "FAKE-PHONE",
            "Fake Phone",
            DeviceKind::Physical,
            DevicePlatform::Ios,
            "27.1",
            "iPhone 18 Pro",
            DeviceState::Unavailable,
            Some("Locked"),
        ),
    ]
}

pub fn sample_reports() -> Vec<DiagnosticReport> {
    let report = |id: &str, kind, process: &str, bundle: Option<&str>, date| DiagnosticReport {
        id: id.into(),
        kind,
        name: id.into(),
        process_name: process.into(),
        bundle_id: bundle.map(Into::into),
        date_is_estimated: false,
        date: at(date),
    };
    vec![
        report(
            "NotesDemo-2026-12-03-101500.ips",
            ReportKind::Crash,
            "NotesDemo",
            Some("com.example.Notes"),
            1_796_292_900,
        ),
        report(
            "NotesDemo-2026-12-02-180210.hang",
            ReportKind::Hang,
            "NotesDemo",
            Some("com.example.Notes"),
            1_796_234_530,
        ),
        report(
            "JetsamEvent-2026-12-01-090000.ips",
            ReportKind::Diagnostic,
            "JetsamEvent",
            None,
            1_796_115_600,
        ),
    ]
}

pub fn sample_logs() -> Vec<LogEntry> {
    vec![
        LogEntry {
            date_is_estimated: false,
            date: at(1_796_292_880),
            level: LogLevel::Notice,
            process: "NotesDemo".into(),
            process_id: Some(4242),
            subsystem: Some("com.example.Notes".into()),
            category: Some("sync".into()),
            message: "Sync started".into(),
        },
        LogEntry {
            date_is_estimated: false,
            date: at(1_796_292_890),
            level: LogLevel::Error,
            process: "NotesDemo".into(),
            process_id: Some(4242),
            subsystem: Some("com.example.Notes".into()),
            category: Some("sync".into()),
            message: "Sync failed: the server returned 503".into(),
        },
        LogEntry {
            date_is_estimated: false,
            date: at(1_796_292_895),
            level: LogLevel::Info,
            process: "SpringBoard".into(),
            process_id: Some(60),
            subsystem: None,
            category: None,
            message: "Application com.example.Notes did become active".into(),
        },
    ]
}

pub fn sample_apps() -> Vec<AppInfo> {
    let app = |id: &str, name: &str, system| AppInfo {
        bundle_id: id.into(),
        name: name.into(),
        version: Some(if system { "26.3" } else { "1.2" }.into()),
        is_system_app: system,
        is_developer_app: !system,
        is_removable: !system,
        process_id: None,
    };
    vec![
        app("com.apple.mobilesafari", "Safari", true),
        app("com.apple.Preferences", "Settings", true),
        app("com.example.Notes", "Notes Demo", false),
    ]
}

pub fn sample_tree(size: Size) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, size.width, size.height))
        .label("Notes Demo")
        .children(vec![
            UiElement::new("StaticText", Rect::new(24.0, 120.0, 200.0, 34.0))
                .label("Welcome")
                .traits(&["header"]),
            UiElement::new("TextField", Rect::new(24.0, 200.0, size.width - 48.0, 44.0))
                .label("Email")
                .value("")
                .identifier("email-field"),
            UiElement::new("Button", Rect::new(24.0, 270.0, size.width - 48.0, 50.0))
                .label("Sign In")
                .identifier("sign-in"),
            UiElement::new("Button", Rect::new(24.0, 340.0, 80.0, 44.0))
                .label("Help")
                .disabled(),
        ])
}

/// A simulator in its factory state: every setting a simulator has reported, the location not
/// simulated, and no emulated battery, network link or cellular radio.
pub fn sample_settings() -> DeviceSettingsState {
    DeviceSettingsState {
        appearance: Some(Appearance::Light),
        content_size: Some(ContentSize::Large),
        increase_contrast: Some(false),
        reduce_motion: Some(false),
        reduce_transparency: Some(false),
        show_borders: Some(false),
        voice_over: Some(false),
        slow_animations: Some(false),
        color_filter: Some(ColorFilter::None),
        liquid_glass: Some(0.0),
        liquid_glass_tint_only: false,
        volume: Some(0.5),
        simulated_location: None,
        ..Default::default()
    }
}

fn apply_to(state: &mut DeviceSettingsState, setting: DeviceSetting) {
    match setting {
        DeviceSetting::Appearance(v) => state.appearance = Some(v),
        DeviceSetting::ContentSize(v) => state.content_size = Some(v),
        DeviceSetting::IncreaseContrast(v) => state.increase_contrast = Some(v),
        DeviceSetting::ReduceMotion(v) => state.reduce_motion = Some(v),
        DeviceSetting::ReduceTransparency(v) => state.reduce_transparency = Some(v),
        DeviceSetting::ShowBorders(v) => state.show_borders = Some(v),
        DeviceSetting::VoiceOver(v) => state.voice_over = Some(v),
        DeviceSetting::SlowAnimations(v) => state.slow_animations = Some(v),
        DeviceSetting::ColorFilter(v) => state.color_filter = Some(v),
        DeviceSetting::LiquidGlass(v) => state.liquid_glass = Some(v.clamp(0.0, 1.0)),
        DeviceSetting::Volume(v) => state.volume = Some(v.clamp(0.0, 1.0)),
        DeviceSetting::BatteryLevel(v) => state.battery_level = Some(v.min(100)),
        DeviceSetting::Charger(v) => state.charger = Some(v),
        DeviceSetting::BatteryStatus(v) => state.battery_status = Some(v),
        DeviceSetting::BatteryHealth(v) => state.battery_health = Some(v),
        DeviceSetting::NetworkSpeed(v) => state.network_speed = Some(v),
        DeviceSetting::NetworkLatency(v) => state.network_latency = Some(v),
        DeviceSetting::CellularData(v) => state.cellular_data = Some(v),
        DeviceSetting::CellularVoice(v) => state.cellular_voice = Some(v),
        DeviceSetting::SignalStrength(v) => {
            state.signal_strength = Some(v.min(MAX_SIGNAL_STRENGTH))
        }
        DeviceSetting::AirplaneMode(v) => state.airplane_mode = Some(v),
    }
}

/// Why the fake cannot set airplane mode until a test gives it one.
pub const FAKE_NO_AIRPLANE_REASON: &str = "Only an Android device has airplane mode to set.";

/// Why the fake cannot change the battery, the network link or the cellular radio.
pub const FAKE_NO_EMULATOR_REASON: &str =
    "Only an Android emulator has an emulated battery, network link and cellular radio.";

fn clear_setting(state: &mut DeviceSettingsState, key: SettingKey) {
    match key {
        SettingKey::Appearance => state.appearance = None,
        SettingKey::ContentSize => state.content_size = None,
        SettingKey::IncreaseContrast => state.increase_contrast = None,
        SettingKey::ReduceMotion => state.reduce_motion = None,
        SettingKey::ReduceTransparency => state.reduce_transparency = None,
        SettingKey::ShowBorders => state.show_borders = None,
        SettingKey::VoiceOver => state.voice_over = None,
        SettingKey::SlowAnimations => state.slow_animations = None,
        SettingKey::ColorFilter => state.color_filter = None,
        SettingKey::LiquidGlass => state.liquid_glass = None,
        SettingKey::Volume => state.volume = None,
        SettingKey::BatteryLevel => state.battery_level = None,
        SettingKey::Charger => state.charger = None,
        SettingKey::BatteryStatus => state.battery_status = None,
        SettingKey::BatteryHealth => state.battery_health = None,
        SettingKey::NetworkSpeed => state.network_speed = None,
        SettingKey::NetworkLatency => state.network_latency = None,
        SettingKey::CellularData => state.cellular_data = None,
        SettingKey::CellularVoice => state.cellular_voice = None,
        SettingKey::SignalStrength => state.signal_strength = None,
        SettingKey::AirplaneMode => state.airplane_mode = None,
        SettingKey::SimulatedLocation => state.simulated_location = None,
    }
}

/// Appends `text` to the value of the first element that has the `focused` trait, or else the
/// one whose identifier is `hidden_focus`. Does nothing when there is none.
fn append_to_focused(root: &mut UiElement, text: &str, hidden_focus: Option<&str>) {
    fn find<'a>(
        element: &'a mut UiElement,
        wanted: &dyn Fn(&UiElement) -> bool,
    ) -> Option<&'a mut UiElement> {
        if wanted(element) {
            return Some(element);
        }
        element
            .children
            .iter_mut()
            .find_map(|child| find(child, wanted))
    }
    let focused = |e: &UiElement| e.traits.iter().any(|t| t == "focused");
    let hidden = |e: &UiElement| hidden_focus.is_some_and(|id| e.identifier.as_deref() == Some(id));
    let target = match find(root, &focused) {
        Some(element) => Some(element),
        None => find(root, &hidden),
    };
    if let Some(element) = target {
        let mut value = element.value.take().unwrap_or_default();
        value.push_str(text);
        element.value = Some(value);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FakeEvent {
    /// Copy, or Cut, pressed by `copy_selection`.
    Copied {
        cut: bool,
    },
    ClipboardSet(String),
    Touch(TouchPhase, Point),
    /// A touch from any finger but the first.
    ExtraTouch(TouchPoint),
    Key(HidKey, KeyPhase),
    ReplaceText(usize),
    ImeAction,
    Button(HardwareButton),
    /// A button pressed and held for the duration.
    HeldButton(HardwareButton, Duration),
    /// The Digital Crown turned by an amount over a duration.
    Crown(f64, Duration),
    /// A foldable asked to fold or unfold.
    Fold(FoldRequest),
    SystemAction(SystemAction),
    EmulatorEvent(EmulatorEvent),
    Utility(DeviceUtility),
    Screenshot(ScreenshotRequest),
    Launch(String),
    Terminate(String),
    Install(PathBuf),
    Uninstall(String),
    ClearAppData(String),
    OpenUrl(String),
    DownloadAppData(String),
    Setting(DeviceSetting),
    /// `None` clears the simulated location.
    Location(Option<GeoLocation>),
    Route(Vec<GeoLocation>, f64),
    /// A push notification: the payload as sent, and the app.
    Push(Vec<u8>, String),
    Permission(PermissionChange, PrivacyService, Option<String>),
    /// `None` removes every status bar override.
    StatusBar(Option<StatusBarOverride>),
    KeychainReset,
    /// The simulator camera's source; `None` turned it off.
    CameraFeed(Option<CameraSource>),
    Paste {
        text: String,
        insert: bool,
    },
    /// An app launched with the simulator camera.
    LaunchWithCamera(String),
    /// A snapshot saved, loaded or deleted, by name.
    SnapshotSaved(String),
    SnapshotLoaded(String),
    SnapshotDeleted(String),
    /// The device was turned.
    Rotate(DeviceOrientation),
    /// The system Back (Android's key, a TV's Menu button).
    SystemBack,
    /// The device hid its keyboard by itself.
    HideKeyboard,
    ToggleKeyboard,
    ResetRecentKeyboard,
    /// A preference saved: app, domain, key and the JSON value.
    UserDefaultSet(String, String, String, serde_json::Value),
    /// A preference deleted: app, domain and key.
    UserDefaultRemoved(String, String, String),
    /// The language and region were set.
    LocaleSet(DeviceLocale),
    /// A file written into an app's container: app, path and size.
    AppFileWritten(String, String, u64),
    /// Photos or videos added, with the size of each file when it was added.
    MediaAdded(Vec<u64>),
}

/// A file in the fake's app containers.
#[derive(Clone)]
struct FakeFile {
    data: Vec<u8>,
    modified: i64,
    /// Makes a link: listings show it as a link and pulls and pushes through it are refused, as
    /// a real backend refuses one that leaves the container.
    link: bool,
}

type HitTest = Arc<dyn Fn(Point) -> DeviceResult<Option<UiElement>> + Send + Sync>;

struct SessionState {
    emulator_generation: Option<String>,
    review_registration: String,
    events: Vec<FakeEvent>,
    tree: UiElement,
    hit_test: Option<HitTest>,
    /// What the next reads of the tree return, one each, before `tree`: a screen that is still
    /// moving.
    earlier_trees: VecDeque<UiElement>,
    /// How many times the tree was read.
    tree_reads: usize,
    target_reads: usize,
    tap_decision: crate::device::TapDecision,
    decisions: Vec<Vec<String>>,
    display_change_tokens: VecDeque<u64>,
    person_inputs: u64,
    display_still_since: Option<tokio::time::Instant>,
    install_time: Duration,
    /// How the next installs fail, once their time passed.
    install_failure: Option<DeviceError>,
    tree_read_at: Option<tokio::time::Instant>,
    /// The process each read of the tree reports, one per read; the last one stays. Empty for a
    /// device that cannot say.
    tree_process_ids: VecDeque<i32>,
    tree_process_id: Option<i32>,
    /// How many times the foreground app was asked for.
    foreground_reads: usize,
    /// Launches leave the app that was in front there.
    launches_stay_behind: bool,
    apps: Vec<AppInfo>,
    foreground: Option<String>,
    orientation: DeviceOrientation,
    orientation_reports: VecDeque<DeviceOrientation>,
    reports: Vec<DiagnosticReport>,
    /// What `read_diagnostic_report` returns for every report.
    report_data: Vec<u8>,
    logs: Vec<LogEntry>,
    settings: DeviceSettingsState,
    /// Settings this device cannot change, with the reason.
    unsupported_settings: HashMap<SettingKey, String>,
    /// Every launch with the options it was given, in order.
    launches: Vec<(String, AppLaunchOptions)>,
    /// False for a device that cannot do app actions: they fail with `Unsupported`.
    app_actions_supported: bool,
    clipboard_unavailable: Option<String>,
    clipboard: String,
    selection: Option<String>,
    /// The device's pasteboard text, set by `paste_text` and `set_pasteboard`.
    pasteboard: Option<String>,
    /// False for a device without the simulator camera.
    camera_supported: bool,
    /// What each app has saved, by bundle identifier: its own domain first, then its groups.
    user_defaults: HashMap<String, Vec<DomainContents>>,
    /// What the status bar is overridden with now.
    status_bar: Option<StatusBarOverride>,
    /// An element (by identifier) that receives typed text without saying it has focus, like a
    /// backend that cannot report focus.
    hidden_focus: Option<String>,
    /// Typing with no `focused` element fails, as the physical driver does.
    refuse_unfocused: bool,
    typing_failure: Option<String>,
    typing_routes: Vec<TypingRoute>,
    /// What a foldable reports; `None` for a device that does not fold.
    posture: Option<PostureState>,
    /// Every touch waits this long, so tests can catch a gesture in the middle.
    touch_delay: Duration,
    /// The touches recorded when each `prepare_for_input` came.
    prepared: Vec<usize>,
    /// Every screenshot takes this long to come back.
    screenshot_delay: Duration,
    /// The bytes every screenshot comes back as; [`TINY_PNG`] unless a test changes the screen.
    screen_image: Vec<u8>,
    /// Set: every screenshot fails with this message.
    screenshot_failure: Option<String>,
    /// False for a device that cannot be turned: `rotate_to` fails with `Unsupported`.
    rotation_supported: bool,
    /// What the UI tree becomes after the next tap, once.
    tree_after_tap: Option<UiElement>,
    /// What the UI tree becomes after each of the next touches ends, one per touch, after
    /// `tree_after_tap`.
    trees_after_touches: VecDeque<UiElement>,
    /// A scrolling container whose tree replaces `tree`, and the finger moving it.
    scroll: Option<FakeScroll>,
    finger: Option<Finger>,
    tree_after_toggle: Option<UiElement>,
    hit_test_result: Option<UiElement>,
    scripted_hits: VecDeque<Option<UiElement>>,
    native_tap_tree: Option<UiElement>,
    /// Bundle ids running now; `None` for a device that cannot tell.
    running: Option<Vec<String>>,
    /// Whether the device's own keyboard is up (Android, which hides it by itself).
    keyboard_up: bool,
    recent_keyboard: bool,
    /// The language and region; `None` for a device that cannot read or change them.
    locale: Option<DeviceLocale>,
    /// What `set_locale` reports it restarted.
    locale_change: LocaleChange,
    /// The zone `set_time_zone` chose; `None` while the device follows its default.
    time_zone: Option<String>,
    /// Whether a face or finger is enrolled.
    biometrics: bool,
    /// Each app's recorded permission decisions, by service: `granted`, `denied` or `limited`.
    permissions: HashMap<String, std::collections::BTreeMap<String, String>>,
    /// Files by app and container, then by path relative to the container. Folders are the
    /// paths above the files.
    files: HashMap<(String, AppContainer), std::collections::BTreeMap<String, FakeFile>>,
    /// False for a device that cannot reach app containers.
    files_supported: bool,
    /// Makes `pull_app_file` fail with this message, to test what happens when a copy cannot be
    /// kept.
    pull_failure: Option<String>,
    /// The emulator's snapshots, newest first; `None` for a device that keeps none.
    snapshots: Option<Vec<crate::snapshot::EmulatorSnapshot>>,
}

fn fake_file_entry(name: &str, file: &FakeFile) -> AppFileEntry {
    AppFileEntry {
        name: name.to_owned(),
        kind: if file.link {
            FileKind::Link
        } else {
            FileKind::File
        },
        size: file.data.len() as u64,
        modified: Some(file.modified),
    }
}

/// The domains of an installed app. An app that is not installed, or has none saved, is an error
/// that says so, like a real device.
fn fake_defaults_of<'a>(
    state: &'a SessionState,
    bundle_id: &str,
) -> DeviceResult<&'a [DomainContents]> {
    if !state.apps.iter().any(|a| a.bundle_id == bundle_id) {
        return Err(DeviceError::OperationFailed(format!(
            "{bundle_id} is not installed, so it has no preferences to show. Install it first."
        )));
    }
    Ok(state
        .user_defaults
        .get(bundle_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]))
}

fn fake_domain_index(contents: &[DomainContents], domain: Option<&str>) -> DeviceResult<usize> {
    match domain {
        None if contents.is_empty() => Err(DeviceError::OperationFailed(
            "The app has no preferences domain.".into(),
        )),
        None => Ok(0),
        Some(name) => contents
            .iter()
            .position(|c| c.domain.name == name)
            .ok_or_else(|| unknown_fake_domain(name, contents)),
    }
}

fn unknown_fake_domain(name: &str, contents: &[DomainContents]) -> DeviceError {
    let known: Vec<&str> = contents.iter().map(|c| c.domain.name.as_str()).collect();
    DeviceError::OperationFailed(format!(
        "\"{name}\" is not one of this app's preference domains. It has: {}.",
        known.join(", ")
    ))
}

/// A scrolling container for tests: what the tree shows at each content offset, and how a touch
/// moves the offset. A finger moving toward the start (up, or left) moves the content the other
/// way, revealing what lies after it, as on a phone.
#[derive(Clone)]
pub struct FakeScroll {
    /// The tree at a content offset, in points from the start.
    pub render: Arc<dyn Fn(f64) -> UiElement + Send + Sync>,
    pub offset: f64,
    /// The largest offset: the end of the content.
    pub max: f64,
    pub vertical: bool,
    /// The content moves by the finger's travel times this. 1 for a container that tracks the
    /// finger; more for one that overshoots.
    pub gain: f64,
    /// Added travel, as a share of the finger's, for a finger that was still moving fast over its
    /// last two samples (a swipe), even if it then held still before lifting: momentum. A
    /// finger that slowed down first adds none.
    pub momentum: f64,
    /// A touch that begins here does not move the content: it lands on something else.
    pub dead_zone: Option<Rect>,
}

impl FakeScroll {
    pub fn new(max: f64, render: impl Fn(f64) -> UiElement + Send + Sync + 'static) -> Self {
        Self {
            render: Arc::new(render),
            offset: 0.0,
            max,
            vertical: true,
            gain: 1.0,
            momentum: 0.5,
            dead_zone: None,
        }
    }
}

/// The finger of a touch in progress, for [`FakeScroll`]: where it began and its last two
/// samples.
struct Finger {
    start: Point,
    previous: (Point, tokio::time::Instant),
    last: (Point, tokio::time::Instant),
}

/// The speed, in points per second, above which a [`FakeScroll`] flings.
const FLING_SPEED: f64 = 250.0;

pub struct FakeSession {
    base_capabilities: Capabilities,
    device: DeviceDescriptor,
    display: DisplayInfo,
    state: Mutex<SessionState>,
}

impl FakeSession {
    pub fn set_emulator_generation(&self, value: &str) {
        let mut state = self.state();
        if state.emulator_generation.as_deref() != Some(value) {
            state.review_registration = uuid::Uuid::new_v4().to_string();
            state.emulator_generation = Some(value.into());
        }
    }

    pub fn review_registration(&self) -> String {
        self.state().review_registration.clone()
    }

    pub fn new(device: DeviceDescriptor) -> Self {
        Self::with_display(
            device,
            DisplayInfo {
                pixel_width: 1206.0,
                pixel_height: 2622.0,
                scale: 3.0,
            },
        )
    }

    pub fn with_capabilities(mut self, capabilities: Capabilities) -> Self {
        self.base_capabilities = capabilities;
        self
    }

    pub fn with_display(device: DeviceDescriptor, display: DisplayInfo) -> Self {
        let tree = sample_tree(display.point_size());
        Self {
            base_capabilities: Capabilities(0x7FFF),
            device,
            display,
            state: Mutex::new(SessionState {
                emulator_generation: None,
                review_registration: uuid::Uuid::new_v4().to_string(),
                events: Vec::new(),
                tree,
                hit_test: None,
                earlier_trees: VecDeque::new(),
                tree_reads: 0,
                target_reads: 0,
                tap_decision: crate::device::TapDecision::Disabled,
                decisions: Vec::new(),
                display_change_tokens: VecDeque::new(),
                person_inputs: 0,
                display_still_since: None,
                install_time: Duration::ZERO,
                install_failure: None,
                tree_read_at: None,
                tree_process_ids: VecDeque::new(),
                tree_process_id: None,
                foreground_reads: 0,
                launches_stay_behind: false,
                apps: sample_apps(),
                foreground: None,
                orientation: DeviceOrientation::Portrait,
                orientation_reports: VecDeque::new(),
                reports: sample_reports(),
                report_data: SAMPLE_CRASH_REPORT.as_bytes().to_vec(),
                logs: sample_logs(),
                settings: sample_settings(),
                unsupported_settings: HashMap::new(),
                launches: Vec::new(),
                app_actions_supported: true,
                clipboard_unavailable: None,
                clipboard: String::new(),
                selection: None,
                pasteboard: None,
                camera_supported: true,
                user_defaults: HashMap::new(),
                status_bar: None,
                hidden_focus: None,
                refuse_unfocused: false,
                typing_failure: None,
                typing_routes: Vec::new(),
                posture: None,
                touch_delay: Duration::ZERO,
                prepared: Vec::new(),
                screenshot_delay: Duration::ZERO,
                screen_image: TINY_PNG.to_vec(),
                screenshot_failure: None,
                rotation_supported: true,
                tree_after_tap: None,
                trees_after_touches: VecDeque::new(),
                scroll: None,
                finger: None,
                tree_after_toggle: None,
                hit_test_result: None,
                scripted_hits: VecDeque::new(),
                native_tap_tree: None,
                running: Some(Vec::new()),
                keyboard_up: false,
                recent_keyboard: false,
                locale: None,
                locale_change: LocaleChange::default(),
                time_zone: None,
                biometrics: false,
                permissions: HashMap::new(),
                files: HashMap::new(),
                files_supported: true,
                pull_failure: None,
                snapshots: None,
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, SessionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn move_scroll(&self, phase: TouchPhase, at: Point) {
        let mut state = self.state();
        let now = tokio::time::Instant::now();
        match phase {
            TouchPhase::Began => {
                state.finger = Some(Finger {
                    start: at,
                    previous: (at, now),
                    last: (at, now),
                });
            }
            TouchPhase::Moved => {
                if let Some(finger) = state.finger.as_mut() {
                    finger.previous = finger.last;
                    finger.last = (at, now);
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(finger) = state.finger.take() else {
                    return;
                };
                let ((from, then), (to, last)) = (finger.previous, finger.last);
                let seconds = last.duration_since(then).as_secs_f64();
                let step = ((to.x - from.x).powi(2) + (to.y - from.y).powi(2)).sqrt();
                let flung = seconds > 0.0 && step / seconds > FLING_SPEED;
                let Some(scroll) = state.scroll.as_mut() else {
                    return;
                };
                if scroll
                    .dead_zone
                    .is_some_and(|zone| zone.contains(finger.start))
                {
                    return;
                }
                let travel = if scroll.vertical {
                    finger.start.y - at.y
                } else {
                    finger.start.x - at.x
                };
                let momentum = if flung { scroll.momentum } else { 0.0 };
                scroll.offset =
                    (scroll.offset + travel * (scroll.gain + momentum)).clamp(0.0, scroll.max);
            }
        }
    }

    pub fn events(&self) -> Vec<FakeEvent> {
        self.state().events.clone()
    }

    pub fn clear_events(&self) {
        self.state().events.clear();
    }

    /// Finger-0 touches only.
    pub fn touches(&self) -> Vec<(TouchPhase, Point)> {
        self.events()
            .into_iter()
            .filter_map(|e| {
                if let FakeEvent::Touch(phase, point) = e {
                    Some((phase, point))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Makes the device a foldable that reports `state`.
    pub fn set_posture_state(&self, state: PostureState) {
        self.state().posture = Some(state);
    }

    /// Each display token read advances the sequence until it reaches the last token.
    pub fn set_display_change_tokens(&self, tokens: &[u64]) {
        self.state().display_change_tokens = tokens.iter().copied().collect();
    }

    /// A person touches the device themselves, which leaves `tree` on its screen.
    pub fn person_opens(&self, tree: UiElement) {
        self.state().person_inputs += 1;
        self.set_ui_tree(tree);
    }

    /// The display drew its last frame `ago`, and draws none until this is called again.
    pub fn set_display_still(&self, ago: Duration) {
        self.state().display_still_since = tokio::time::Instant::now().checked_sub(ago);
    }

    /// The display keeps drawing for `time`, and then no more.
    pub fn set_display_moving_for(&self, time: Duration) {
        self.state().display_still_since = Some(tokio::time::Instant::now() + time);
    }

    /// An install takes `time`, and counts as done (and as an event) only after it.
    pub fn set_install_time(&self, time: Duration) {
        self.state().install_time = time;
    }

    /// Makes every install fail with `failure`, or work again with `None`.
    pub fn set_install_failure(&self, failure: Option<DeviceError>) {
        self.state().install_failure = failure;
    }

    /// Puts text on the pasteboard as if something on the device had copied it.
    pub fn set_pasteboard(&self, text: Option<&str>) {
        self.state().pasteboard = text.map(str::to_owned);
    }

    pub fn set_ui_tree(&self, tree: UiElement) {
        self.state().tree = tree;
    }

    /// Makes the next reads of the tree report these processes, one per read, the last one for
    /// every read after.
    pub fn set_tree_process_ids(&self, ids: &[i32]) {
        self.state().tree_process_ids = ids.iter().copied().collect();
    }

    /// Makes launches leave the app that was in front there.
    pub fn set_launches_stay_behind(&self, behind: bool) {
        self.state().launches_stay_behind = behind;
    }

    /// How many times the foreground app has been asked for.
    pub fn foreground_reads(&self) -> usize {
        self.state().foreground_reads
    }

    pub fn set_hit_test(
        &self,
        hit_test: impl Fn(Point) -> DeviceResult<Option<UiElement>> + Send + Sync + 'static,
    ) {
        self.state().hit_test = Some(Arc::new(hit_test));
    }

    pub fn set_tap_decision(&self, decision: crate::device::TapDecision) {
        self.state().tap_decision = decision;
    }

    pub fn decision_inputs(&self) -> Vec<Vec<String>> {
        self.state().decisions.clone()
    }

    /// How many times the tree (the screen's elements) has been read.
    pub fn tree_reads(&self) -> usize {
        self.state().tree_reads
    }

    /// How many reads were allowed to narrow hit testing for a gesture.
    pub fn target_reads(&self) -> usize {
        self.state().target_reads
    }

    /// Makes the next reads of the tree return these, one each, before the tree set with
    /// `set_ui_tree`: a screen whose elements are still moving into place.
    pub fn show_ui_trees_first(&self, trees: Vec<UiElement>) {
        self.state().earlier_trees = trees.into();
    }

    pub fn set_orientation(&self, orientation: DeviceOrientation) {
        self.state().orientation = orientation;
    }

    pub fn report_orientations_first(&self, reports: Vec<DeviceOrientation>) {
        self.state().orientation_reports = reports.into();
    }

    /// Replaces the installed apps.
    pub fn set_apps(&self, apps: Vec<AppInfo>) {
        self.state().apps = apps;
    }

    /// A device that cannot be turned, like a real phone.
    pub fn set_rotation_supported(&self, supported: bool) {
        self.state().rotation_supported = supported;
    }

    /// The tree the next tap leaves behind, once: a screen that changes when touched.
    pub fn set_tree_after_tap(&self, tree: UiElement) {
        self.state().tree_after_tap = Some(tree);
    }

    /// Makes the screen a scrolling container: reads show `scroll`'s tree at its offset, and
    /// touches move it.
    pub fn set_scroll(&self, scroll: FakeScroll) {
        self.state().scroll = Some(scroll);
    }

    /// The scrolling container's offset now.
    pub fn scroll_offset(&self) -> Option<f64> {
        self.state().scroll.as_ref().map(|scroll| scroll.offset)
    }

    /// Each touch that ends from now on turns the tree into the next of `trees`.
    pub fn set_trees_after_touches(&self, trees: Vec<UiElement>) {
        self.state().trees_after_touches = trees.into();
    }

    pub fn set_native_tap_tree(&self, tree: UiElement) {
        self.state().native_tap_tree = Some(tree);
    }

    pub fn set_hit_sequence(&self, hits: Vec<Option<UiElement>>) {
        self.state().scripted_hits = hits.into();
    }

    pub fn remaining_hits(&self) -> usize {
        self.state().scripted_hits.len()
    }

    /// The tree `toggle_keyboard` leaves on the screen.
    pub fn set_tree_after_toggle(&self, tree: UiElement) {
        self.state().tree_after_toggle = Some(tree);
    }

    pub fn set_hit_test_result(&self, node: Option<UiElement>) {
        self.state().hit_test_result = node;
    }

    /// The apps running now, or `None` for a device that cannot tell.
    pub fn set_running_apps(&self, running: Option<Vec<&str>>) {
        self.state().running = running.map(|ids| ids.into_iter().map(str::to_owned).collect());
    }

    /// Whether the device's own keyboard is up, for devices that hide it by themselves.
    pub fn set_keyboard_up(&self, up: bool) {
        self.state().keyboard_up = up;
    }

    pub fn set_recent_keyboard(&self, recent: bool) {
        self.state().recent_keyboard = recent;
    }

    /// How many touches had been sent each time a tool said that one was coming.
    pub fn prepared_for_input(&self) -> Vec<usize> {
        self.state().prepared.clone()
    }

    pub fn set_touch_delay(&self, delay: Duration) {
        self.state().touch_delay = delay;
    }

    /// Makes every screenshot take `delay` to come back, so a test can change who holds the
    /// device while one is read.
    pub fn set_screenshot_delay(&self, delay: Duration) {
        self.state().screenshot_delay = delay;
    }

    /// What screenshots return from now on, so a test can make the screen change.
    pub fn set_screen_image(&self, data: Vec<u8>) {
        self.state().screen_image = data;
    }

    /// Makes every screenshot fail with `message` from now on; `None` lets them work again.
    pub fn fail_screenshots(&self, message: Option<&str>) {
        self.state().screenshot_failure = message.map(str::to_owned);
    }

    pub fn set_reports(&self, reports: Vec<DiagnosticReport>) {
        self.state().reports = reports;
    }

    /// What every report reads as.
    pub fn set_report_data(&self, data: Vec<u8>) {
        self.state().report_data = data;
    }

    pub fn set_logs(&self, logs: Vec<LogEntry>) {
        self.state().logs = logs;
    }

    /// Every launch so far with the options it was given, oldest first.
    pub fn launches(&self) -> Vec<(String, AppLaunchOptions)> {
        self.state().launches.clone()
    }

    /// Makes push notifications, permissions, the status bar and the keychain unsupported, as
    /// they are on a physical device.
    pub fn set_camera_supported(&self, supported: bool) {
        self.state().camera_supported = supported;
    }

    /// Why the clipboard cannot be reached; `None`, the default, for a device that has one.
    pub fn set_clipboard_unavailable(&self, reason: Option<&str>) {
        self.state().clipboard_unavailable = reason.map(str::to_owned);
    }

    pub fn set_clipboard_contents(&self, text: &str) {
        self.state().clipboard = text.to_owned();
    }

    /// What the next Copy or Cut puts on the clipboard; `None` for nothing selected.
    pub fn set_selection(&self, text: Option<&str>) {
        self.state().selection = text.map(str::to_owned);
    }

    pub fn set_app_actions_supported(&self, supported: bool) {
        self.state().app_actions_supported = supported;
    }

    /// Gives `bundle_id` a preferences domain holding `entries` (JSON values by key). The first
    /// domain added for an app is its own, named like it; give an app group a `kind` of
    /// [`DomainKind::AppGroup`].
    pub fn add_user_defaults(
        &self,
        bundle_id: &str,
        name: &str,
        kind: DomainKind,
        entries: serde_json::Value,
    ) {
        let entries = entries.as_object().cloned().unwrap_or_default();
        self.state()
            .user_defaults
            .entry(bundle_id.to_owned())
            .or_default()
            .push(DomainContents {
                domain: DefaultsDomain {
                    name: name.to_owned(),
                    kind,
                },
                entries,
            });
    }

    /// The value saved under `key` in `domain` of `bundle_id` now.
    pub fn user_default_now(
        &self,
        bundle_id: &str,
        domain: &str,
        key: &str,
    ) -> Option<serde_json::Value> {
        self.state()
            .user_defaults
            .get(bundle_id)?
            .iter()
            .find(|contents| contents.domain.name == domain)?
            .entries
            .get(key)
            .cloned()
    }

    /// Gives the device a language and region, and what `set_locale` says it restarted. Without
    /// this the device cannot read or change them.
    pub fn set_locale_support(&self, locale: DeviceLocale, change: LocaleChange) {
        let mut state = self.state();
        state.locale = Some(locale);
        state.locale_change = change;
    }

    /// The zone `set_time_zone` chose, if any.
    pub fn time_zone_now(&self) -> Option<String> {
        self.state().time_zone.clone()
    }

    pub fn biometrics_enrolled(&self) -> bool {
        self.state().biometrics
    }

    /// Records a permission decision as if the person had answered the app's prompt.
    pub fn set_permission(&self, bundle_id: &str, service: &str, authorization: &str) {
        self.state()
            .permissions
            .entry(bundle_id.into())
            .or_default()
            .insert(service.into(), authorization.into());
    }

    /// The app's recorded decisions, by service.
    pub fn permissions_now(&self, bundle_id: &str) -> Vec<(String, String)> {
        self.state()
            .permissions
            .get(bundle_id)
            .into_iter()
            .flatten()
            .map(|(service, decision)| (service.clone(), decision.clone()))
            .collect()
    }

    /// The language and region now.
    pub fn locale_now(&self) -> Option<DeviceLocale> {
        self.state().locale.clone()
    }

    /// Puts a file in an app's container (the fake does not check that the app is installed).
    pub fn add_app_file(&self, bundle_id: &str, container: &AppContainer, path: &str, data: &[u8]) {
        self.state()
            .files
            .entry((bundle_id.to_owned(), container.clone()))
            .or_default()
            .insert(
                path.to_owned(),
                FakeFile {
                    data: data.to_vec(),
                    modified: 1_796_292_000,
                    link: false,
                },
            );
    }

    /// Puts a link in an app's container that points outside it.
    pub fn add_app_link(&self, bundle_id: &str, container: &AppContainer, path: &str) {
        self.state()
            .files
            .entry((bundle_id.to_owned(), container.clone()))
            .or_default()
            .insert(
                path.to_owned(),
                FakeFile {
                    data: Vec::new(),
                    modified: 1_796_292_000,
                    link: true,
                },
            );
    }

    /// What the file at `path` holds now.
    pub fn app_file_now(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> Option<Vec<u8>> {
        self.state()
            .files
            .get(&(bundle_id.to_owned(), container.clone()))?
            .get(path)
            .map(|file| file.data.clone())
    }

    pub fn set_app_files_supported(&self, supported: bool) {
        self.state().files_supported = supported;
    }

    /// Makes every pull fail with `message`, or work again with `None`.
    pub fn set_pull_failure(&self, message: Option<&str>) {
        self.state().pull_failure = message.map(str::to_owned);
    }

    /// Makes the device keep snapshots, like an Android emulator, starting with these.
    pub fn set_snapshots(&self, snapshots: Option<Vec<crate::snapshot::EmulatorSnapshot>>) {
        self.state().snapshots = snapshots;
    }

    /// The snapshots the device keeps now.
    pub fn snapshots(&self) -> Option<Vec<crate::snapshot::EmulatorSnapshot>> {
        self.state().snapshots.clone()
    }

    /// What the status bar is overridden with, `None` when it shows the real values.
    pub fn status_bar_now(&self) -> Option<StatusBarOverride> {
        self.state().status_bar.clone()
    }

    pub fn settings_now(&self) -> DeviceSettingsState {
        self.state().settings
    }

    /// Replaces what the device reports, as an Android emulator does with its battery and
    /// network link.
    pub fn set_settings(&self, settings: DeviceSettingsState) {
        self.state().settings = settings;
    }

    /// Makes these settings unsupported, as a simulator is for VoiceOver or colour filters: their
    /// fields read `None`, `settings_support` gives the reason and `apply_setting` fails.
    pub fn set_unsupported_settings(&self, reasons: HashMap<SettingKey, String>) {
        self.state().unsupported_settings = reasons;
    }

    /// Typed text goes to the element with this identifier, though the tree never says it has
    /// focus: what a backend that cannot report focus looks like.
    /// Makes `type_text` fail when no element has the `focused` trait, like a physical device.
    pub fn set_refuse_unfocused(&self, refuse: bool) {
        self.state().refuse_unfocused = refuse;
    }

    /// The routes of the calls that asked for one.
    pub fn typing_routes(&self) -> Vec<TypingRoute> {
        self.state().typing_routes.clone()
    }

    pub fn set_typing_failure(&self, message: Option<&str>) {
        self.state().typing_failure = message.map(str::to_owned);
    }

    fn typing_strokes(text: &str) -> DeviceResult<Vec<Keystroke>> {
        keystrokes_for(text).ok_or_else(|| {
            DeviceError::Unsupported("typing characters outside the US keyboard layout".into())
        })
    }

    pub fn set_hidden_focus(&self, identifier: Option<&str>) {
        self.state().hidden_focus = identifier.map(str::to_owned);
    }

    fn record(&self, event: FakeEvent) {
        self.state().events.push(event);
    }
}

#[async_trait]
impl DeviceSession for FakeSession {
    fn emulator_generation(&self) -> Option<String> {
        self.state().emulator_generation.clone()
    }

    fn device(&self) -> DeviceDescriptor {
        self.device.clone()
    }

    fn capabilities(&self) -> Capabilities {
        let mut capabilities = self.base_capabilities;
        if self.device.platform == DevicePlatform::WatchOs {
            capabilities = capabilities | Capabilities::DIGITAL_CROWN | Capabilities::ACTION_BUTTON;
        }
        if self.state().posture.is_some() {
            capabilities = capabilities | Capabilities::FOLDABLE;
        }
        capabilities
    }

    fn display_info(&self) -> Option<DisplayInfo> {
        Some(self.display)
    }

    fn display_change_token(&self) -> Option<u64> {
        let mut state = self.state();
        let tokens = &mut state.display_change_tokens;
        if tokens.len() > 1 {
            tokens.pop_front()
        } else {
            tokens.front().copied()
        }
    }

    fn person_input_count(&self) -> u64 {
        self.state().person_inputs
    }

    fn display_still_for(&self) -> Option<Duration> {
        self.state()
            .display_still_since
            .map(|since| since.elapsed())
    }

    fn ui_tree_age(&self) -> Option<Duration> {
        self.state().tree_read_at.map(|read| read.elapsed())
    }

    fn ui_tree_process_id(&self) -> Option<i32> {
        self.state().tree_process_id
    }

    fn orientation(&self) -> DeviceOrientation {
        self.state().orientation
    }

    async fn current_orientation(&self) -> DeviceResult<DeviceOrientation> {
        let mut state = self.state();
        Ok(state
            .orientation_reports
            .pop_front()
            .unwrap_or(state.orientation))
    }

    async fn rotate_to(&self, orientation: DeviceOrientation) -> DeviceResult<()> {
        let mut state = self.state();
        if !state.rotation_supported {
            return Err(DeviceError::Unsupported("rotation".into()));
        }
        state.events.push(FakeEvent::Rotate(orientation));
        state.orientation = orientation;
        Ok(())
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        self.record(FakeEvent::Screenshot(request));
        let delay = self.state().screenshot_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        if let Some(message) = self.state().screenshot_failure.clone() {
            return Err(DeviceError::OperationFailed(message));
        }
        let turned = request.quarter_turns % 2 == 1;
        let native_points = self.display.point_size();
        let points = if turned {
            Size::new(native_points.height, native_points.width)
        } else {
            native_points
        };
        let (width, height) = match request.resolution {
            ImageResolution::Native => (
                points.width * self.display.scale,
                points.height * self.display.scale,
            ),
            ImageResolution::Points => (points.width, points.height),
        };
        let ratio = request
            .max_long_edge
            .map_or(1.0, |limit| (f64::from(limit) / width.max(height)).min(1.0));
        let (width, height) = (width * ratio, height * ratio);
        Ok(EncodedScreenshot {
            data: self.state().screen_image.clone(),
            format: request.format,
            image_width: width.round() as u32,
            image_height: height.round() as u32,
            point_size: points,
            scale: self.display.scale,
        })
    }

    fn prepare_for_input(&self) {
        let touches = self.touches().len();
        self.state().prepared.push(touches);
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        let delay = self.state().touch_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        self.record(FakeEvent::Touch(phase, at));
        self.move_scroll(phase, at);
        if phase == TouchPhase::Ended {
            let mut state = self.state();
            if let Some(tree) = state
                .tree_after_tap
                .take()
                .or_else(|| state.trees_after_touches.pop_front())
            {
                state.tree = tree;
            }
        }
        Ok(())
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        for touch in touches {
            if touch.finger == 0 {
                self.send_touch(touch.phase, touch.location).await?;
            } else {
                self.record(FakeEvent::ExtraTouch(*touch));
            }
        }
        Ok(())
    }

    async fn send_key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        self.record(FakeEvent::Key(key, phase));
        Ok(())
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        self.record(FakeEvent::Button(button));
        Ok(())
    }

    async fn hold_button(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        self.record(FakeEvent::HeldButton(button, duration));
        Ok(())
    }

    async fn system_back(&self) -> DeviceResult<()> {
        if !matches!(
            self.device.platform,
            DevicePlatform::Android | DevicePlatform::TvOs
        ) {
            return Err(DeviceError::Unsupported("a system Back key".into()));
        }
        self.record(FakeEvent::SystemBack);
        Ok(())
    }

    async fn hide_keyboard(&self) -> DeviceResult<KeyboardDismissal> {
        if self.device.platform != DevicePlatform::Android {
            return Err(DeviceError::Unsupported("hiding the keyboard".into()));
        }
        let mut state = self.state();
        if !state.keyboard_up {
            return Ok(KeyboardDismissal::NotShown);
        }
        state.keyboard_up = false;
        state.events.push(FakeEvent::HideKeyboard);
        Ok(KeyboardDismissal::Hidden)
    }

    /// A phone or tablet simulator has the toggle. What the screen shows afterwards is the
    /// test's to say, with `set_tree_after_toggle`.
    async fn toggle_keyboard(&self) -> DeviceResult<()> {
        if self.device.kind != DeviceKind::Simulator
            || !matches!(
                self.device.platform,
                DevicePlatform::Ios | DevicePlatform::IpadOs
            )
        {
            return Err(DeviceError::Unsupported(
                "showing and hiding the keyboard".into(),
            ));
        }
        let mut state = self.state();
        state.events.push(FakeEvent::ToggleKeyboard);
        if let Some(tree) = state.tree_after_toggle.take() {
            state.tree = tree;
        }
        Ok(())
    }

    async fn has_recent_keyboard(&self) -> DeviceResult<bool> {
        Ok(self.state().recent_keyboard)
    }

    async fn reset_recent_keyboard(&self) -> DeviceResult<()> {
        let mut state = self.state();
        state.events.push(FakeEvent::ResetRecentKeyboard);
        state.recent_keyboard = false;
        Ok(())
    }

    async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        self.state()
            .running
            .clone()
            .ok_or_else(|| DeviceError::Unsupported("telling which apps run".into()))
    }

    async fn rotate_crown(&self, amount: f64, duration: Duration) -> DeviceResult<()> {
        if !self.capabilities().contains(Capabilities::DIGITAL_CROWN) {
            return Err(DeviceError::Unsupported("the Digital Crown".into()));
        }
        self.record(FakeEvent::Crown(amount, duration));
        Ok(())
    }

    async fn posture_state(&self) -> DeviceResult<PostureState> {
        self.state()
            .posture
            .clone()
            .ok_or_else(|| DeviceError::Unsupported("folding".into()))
    }

    /// Takes the posture asked for, as the simulator does, when the state says it can be set.
    async fn fold(&self, request: FoldRequest) -> DeviceResult<()> {
        let mut state = self.state();
        let Some(posture) = state.posture.as_mut() else {
            return Err(DeviceError::Unsupported("folding".into()));
        };
        let angle = match request {
            FoldRequest::Posture(target) if posture.settable.contains(&target) => {
                target.preset_angle()
            }
            FoldRequest::HingeAngle(degrees) if posture.angle_settable => Some(degrees),
            _ => {
                let reason = posture
                    .unsupported_reason
                    .clone()
                    .unwrap_or_else(|| "this posture cannot be set".into());
                return Err(DeviceError::Unsupported(reason));
            }
        };
        posture.hinge_angle = angle;
        posture.posture = angle.map_or(DevicePosture::Unknown, DevicePosture::for_hinge_angle);
        drop(state);
        self.record(FakeEvent::Fold(request));
        Ok(())
    }

    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        self.record(FakeEvent::SystemAction(action));
        Ok(())
    }

    async fn send_emulator_event(&self, event: &EmulatorEvent) -> DeviceResult<()> {
        if self.device.kind != DeviceKind::Emulator {
            return Err(DeviceError::Unsupported(event.unsupported_feature().into()));
        }
        self.record(FakeEvent::EmulatorEvent(event.clone()));
        Ok(())
    }

    async fn device_utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        if let DeviceUtility::Setting { action, value, .. } = request {
            let mut state = self.state();
            match (action.as_str(), value.as_deref()) {
                // A read is no event: it changes nothing.
                (crate::tools::restore::READ_TIME_ZONE, _) => {
                    return Ok(state.time_zone.clone().unwrap_or_default());
                }
                (crate::tools::restore::READ_ENROLMENT, _) => {
                    return Ok(state.biometrics.to_string());
                }
                ("timezone", Some(zone)) => {
                    state.time_zone = (zone != "reset").then(|| zone.to_owned());
                }
                ("face_id" | "touch_id", Some(value @ ("enroll" | "unenroll"))) => {
                    state.biometrics = value == "enroll";
                }
                _ => {}
            }
        }
        self.record(FakeEvent::Utility(request.clone()));
        Ok("Completed device operation.".into())
    }

    async fn hit_test(&self, _point: Point) -> DeviceResult<Option<UiElement>> {
        let mut state = self.state();
        Ok(state
            .scripted_hits
            .pop_front()
            .unwrap_or_else(|| state.hit_test_result.clone()))
    }

    async fn native_tap_tree(&self) -> DeviceResult<Option<UiElement>> {
        Ok(self.state().native_tap_tree.clone())
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        let mut state = self.state();
        state.tree_reads += 1;
        state.tree_read_at = Some(tokio::time::Instant::now());
        if state.tree_process_ids.len() > 1 {
            state.tree_process_id = state.tree_process_ids.pop_front();
        } else if let Some(&last) = state.tree_process_ids.front() {
            state.tree_process_id = Some(last);
        }
        if let Some(earlier) = state.earlier_trees.pop_front() {
            return Ok(earlier);
        }
        if let Some(scroll) = &state.scroll {
            return Ok((scroll.render)(scroll.offset));
        }
        Ok(state.tree.clone())
    }

    async fn accessibility_hit(&self, at: Point) -> DeviceResult<Option<UiElement>> {
        let hit_test = self
            .state()
            .hit_test
            .clone()
            .ok_or_else(|| DeviceError::Unsupported("hit testing".into()))?;
        hit_test(at)
    }

    async fn choose_tap(&self, _: &str, controls: &[String]) -> crate::device::TapDecision {
        let mut state = self.state();
        state.decisions.push(controls.to_vec());
        state.tap_decision
    }

    async fn ui_tree_for_target(&self) -> DeviceResult<UiElement> {
        self.state().target_reads += 1;
        self.ui_tree().await
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        Ok(self.state().apps.clone())
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        let mut state = self.state();
        state.foreground_reads += 1;
        Ok(state
            .apps
            .iter()
            .find(|a| Some(&a.bundle_id) == state.foreground.as_ref())
            .cloned())
    }

    async fn launch_app(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        let mut state = self.state();
        if !state.apps.iter().any(|a| a.bundle_id == bundle_id) {
            return Err(DeviceError::OperationFailed(format!(
                "{bundle_id} is not installed."
            )));
        }
        state.launches.push((bundle_id.into(), options.clone()));
        state.events.push(FakeEvent::Launch(bundle_id.into()));
        if !state.launches_stay_behind {
            state.foreground = Some(bundle_id.into());
        }
        Ok(Some(4242))
    }

    async fn terminate_app(&self, bundle_id: &str) -> DeviceResult<()> {
        let mut state = self.state();
        state.events.push(FakeEvent::Terminate(bundle_id.into()));
        if state.foreground.as_deref() == Some(bundle_id) {
            state.foreground = None;
        }
        Ok(())
    }

    async fn install_app(&self, path: &Path) -> DeviceResult<()> {
        let time = self.state().install_time;
        if !time.is_zero() {
            tokio::time::sleep(time).await;
        }
        let mut state = self.state();
        state.events.push(FakeEvent::Install(path.to_path_buf()));
        if let Some(failure) = state.install_failure.clone() {
            return Err(failure);
        }
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bundle_id =
            crate::build::bundle_id_of(path).unwrap_or_else(|| format!("com.example.{name}"));
        state.apps.retain(|a| a.bundle_id != bundle_id);
        state.apps.push(AppInfo {
            bundle_id,
            name,
            version: Some("1.0".into()),
            is_system_app: false,
            is_developer_app: true,
            is_removable: true,
            process_id: None,
        });
        Ok(())
    }

    async fn uninstall_app(&self, bundle_id: &str) -> DeviceResult<()> {
        let mut state = self.state();
        state.events.push(FakeEvent::Uninstall(bundle_id.into()));
        state.apps.retain(|a| a.bundle_id != bundle_id);
        Ok(())
    }

    async fn clear_app_data(&self, bundle_id: &str) -> DeviceResult<()> {
        let mut state = self.state();
        if !state
            .apps
            .iter()
            .any(|app| app.bundle_id == bundle_id && !app.is_system_app && app.is_developer_app)
        {
            return Err(DeviceError::OperationFailed(
                "Not an installed test app.".into(),
            ));
        }
        state.events.push(FakeEvent::ClearAppData(bundle_id.into()));
        if state.foreground.as_deref() == Some(bundle_id) {
            state.foreground = None;
        }
        if let Some(running) = &mut state.running {
            running.retain(|app| app != bundle_id);
        }
        state.files.remove(&(bundle_id.into(), AppContainer::Data));
        if let Some(domains) = state.user_defaults.get_mut(bundle_id) {
            domains.retain(|entry| entry.domain.kind != DomainKind::App);
        }
        Ok(())
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        self.record(FakeEvent::OpenUrl(url.into()));
        Ok(())
    }

    async fn download_app_data(&self, bundle_id: &str, directory: &Path) -> DeviceResult<PathBuf> {
        let name = {
            let mut state = self.state();
            let Some(app) = state
                .apps
                .iter()
                .find(|a| a.bundle_id == bundle_id)
                .cloned()
            else {
                return Err(DeviceError::OperationFailed(format!(
                    "{bundle_id} is not installed."
                )));
            };
            state
                .events
                .push(FakeEvent::DownloadAppData(bundle_id.into()));
            app.name
        };
        let package = directory.join(format!("{name}.xcappdata"));
        let documents = package.join("AppData/Documents");
        std::fs::create_dir_all(&documents)
            .map_err(|e| DeviceError::OperationFailed(e.to_string()))?;
        std::fs::write(
            documents.join("notes.txt"),
            format!("Fake data for {bundle_id}\n"),
        )
        .map_err(|e| DeviceError::OperationFailed(e.to_string()))?;
        Ok(package)
    }

    async fn replace_text(&self, text: &str) -> DeviceResult<()> {
        self.record(FakeEvent::ReplaceText(text.len()));
        Ok(())
    }

    async fn ime_action(&self) -> DeviceResult<()> {
        self.record(FakeEvent::ImeAction);
        Ok(())
    }

    // The fake types only on the US keyboard, so it can reject other characters up front.
    async fn check_auto_replacement(&self, text: &str) -> DeviceResult<()> {
        Self::typing_strokes(text).map(|_| ())
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        if let Some(message) = self.state().typing_failure.clone() {
            return Err(DeviceError::OperationFailed(message));
        }
        let strokes = Self::typing_strokes(text)?;
        {
            let state = self.state();
            if state.refuse_unfocused
                && !state
                    .tree
                    .flattened()
                    .iter()
                    .any(|e| e.traits.iter().any(|t| t == "focused"))
            {
                return Err(DeviceError::OperationFailed(
                    "Nothing has keyboard focus. Tap a text field first.".into(),
                ));
            }
        }
        for stroke in strokes {
            self.press(stroke).await?;
        }
        // Like a real field: the text lands in whatever has focus.
        let mut state = self.state();
        let hidden = state.hidden_focus.clone();
        append_to_focused(&mut state.tree, text, hidden.as_deref());
        Ok(())
    }

    /// Records the route. Like a real device, only an iOS or iPadOS simulator types directly.
    async fn type_text_routed(&self, text: &str, route: TypingRoute) -> DeviceResult<()> {
        let simulator = self.device.kind == DeviceKind::Simulator
            && matches!(
                self.device.platform,
                DevicePlatform::Ios | DevicePlatform::IpadOs
            );
        if matches!(route, TypingRoute::Direct | TypingRoute::DirectReplace) && !simulator {
            return Err(DeviceError::Unsupported(
                "direct typing outside an iOS or iPadOS simulator".into(),
            ));
        }
        self.state().typing_routes.push(route);
        if route == TypingRoute::DirectReplace {
            if let Some(message) = self.state().typing_failure.clone() {
                return Err(DeviceError::OperationFailed(message));
            }
            return self.replace_text(text).await;
        }
        self.type_text(text).await
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        let state = self.state();
        let mut settings = state.settings;
        for key in state.unsupported_settings.keys() {
            clear_setting(&mut settings, *key);
        }
        Ok(settings)
    }

    async fn settings_support(&self) -> DeviceSettingsSupport {
        let state = self.state();
        let reasons = state.unsupported_settings.clone();
        let mut support = DeviceSettingsSupport::all();
        // Like a simulator, the fake has none of an emulator's hardware until a test gives it
        // some through `set_settings`.
        for key in SettingKey::EMULATOR_ONLY {
            if !state.settings.reports(key) {
                support.set(
                    key,
                    SettingSupport::Unsupported(FAKE_NO_EMULATOR_REASON.into()),
                );
            }
        }
        if !state.settings.reports(SettingKey::AirplaneMode) {
            support.set(
                SettingKey::AirplaneMode,
                SettingSupport::Unsupported(FAKE_NO_AIRPLANE_REASON.into()),
            );
        }
        drop(state);
        for (key, reason) in reasons {
            support.set(key, SettingSupport::Unsupported(reason));
        }
        support
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        let mut state = self.state();
        if let Some(reason) = state.unsupported_settings.get(&setting.key()) {
            return Err(DeviceError::Unsupported(reason.clone()));
        }
        state.events.push(FakeEvent::Setting(setting));
        apply_to(&mut state.settings, setting);
        Ok(())
    }

    async fn set_simulated_location(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        let mut state = self.state();
        if let Some(reason) = state
            .unsupported_settings
            .get(&SettingKey::SimulatedLocation)
        {
            return Err(DeviceError::Unsupported(reason.clone()));
        }
        state.events.push(FakeEvent::Location(location));
        state.settings.simulated_location = location;
        Ok(())
    }

    async fn play_route(&self, route: &[GeoLocation], speed: f64) -> DeviceResult<()> {
        let mut state = self.state();
        if let Some(reason) = state
            .unsupported_settings
            .get(&SettingKey::SimulatedLocation)
        {
            return Err(DeviceError::Unsupported(reason.clone()));
        }
        let Some(first) = route.first().copied() else {
            return Err(DeviceError::OperationFailed(
                "A route needs at least one point.".into(),
            ));
        };
        state.events.push(FakeEvent::Route(route.to_vec(), speed));
        state.settings.simulated_location = Some(first);
        Ok(())
    }

    async fn send_push_notification(&self, payload: &[u8], bundle_id: &str) -> DeviceResult<()> {
        let mut state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported(
                "sending push notifications".into(),
            ));
        }
        if !state.apps.iter().any(|a| a.bundle_id == bundle_id) {
            return Err(DeviceError::OperationFailed(format!(
                "{bundle_id} is not installed."
            )));
        }
        state
            .events
            .push(FakeEvent::Push(payload.to_vec(), bundle_id.into()));
        Ok(())
    }

    async fn change_permission(
        &self,
        change: PermissionChange,
        service: PrivacyService,
        bundle_id: Option<&str>,
    ) -> DeviceResult<()> {
        let mut state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported("changing permissions".into()));
        }
        if bundle_id.is_none() && change != PermissionChange::Reset {
            return Err(DeviceError::OperationFailed(
                "Granting or refusing a permission needs an app.".into(),
            ));
        }
        state.events.push(FakeEvent::Permission(
            change,
            service,
            bundle_id.map(str::to_owned),
        ));
        match (change, bundle_id) {
            (PermissionChange::Reset, None) => state.permissions.clear(),
            (PermissionChange::Reset, Some(app)) if service == PrivacyService::All => {
                state.permissions.remove(app);
            }
            (PermissionChange::Reset, Some(app)) => {
                if let Some(decisions) = state.permissions.get_mut(app) {
                    decisions.remove(service.as_str());
                }
            }
            (change, Some(app)) => {
                let decision = if change == PermissionChange::Grant {
                    "granted"
                } else {
                    "denied"
                };
                state
                    .permissions
                    .entry(app.to_owned())
                    .or_default()
                    .insert(service.as_str().to_owned(), decision.to_owned());
            }
            (_, None) => {}
        }
        Ok(())
    }

    async fn list_app_permissions(
        &self,
        bundle_id: Option<&str>,
    ) -> DeviceResult<serde_json::Value> {
        let state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported("listing permissions".into()));
        }
        let entries: Vec<serde_json::Value> = state
            .permissions
            .iter()
            .filter(|(app, _)| bundle_id.is_none_or(|wanted| wanted == app.as_str()))
            .flat_map(|(app, decisions)| {
                decisions.iter().map(move |(service, authorization)| {
                    serde_json::json!({"bundle_id":app,"service":service,"authorization":authorization})
                })
            })
            .collect();
        Ok(serde_json::json!({"entries": entries}))
    }

    async fn set_status_bar_override(
        &self,
        status_bar: Option<&StatusBarOverride>,
    ) -> DeviceResult<()> {
        let mut state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported("overriding the status bar".into()));
        }
        let status_bar = status_bar.filter(|s| !s.is_empty()).cloned();
        state.events.push(FakeEvent::StatusBar(status_bar.clone()));
        state.status_bar = status_bar;
        Ok(())
    }

    async fn reset_keychain(&self) -> DeviceResult<()> {
        let mut state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported("resetting the keychain".into()));
        }
        state.events.push(FakeEvent::KeychainReset);
        Ok(())
    }

    async fn simulate_memory_warning(&self) -> DeviceResult<()> {
        if !self.state().app_actions_supported {
            return Err(DeviceError::Unsupported(
                "simulating a memory warning".into(),
            ));
        }
        Ok(())
    }

    fn clipboard_unavailable(&self) -> Option<String> {
        self.state().clipboard_unavailable.clone()
    }

    async fn clipboard_text(&self) -> DeviceResult<String> {
        let state = self.state();
        match &state.clipboard_unavailable {
            Some(reason) => Err(DeviceError::OperationFailed(reason.clone())),
            None => Ok(state.clipboard.clone()),
        }
    }

    async fn set_clipboard_text(&self, text: &str) -> DeviceResult<()> {
        let mut state = self.state();
        if let Some(reason) = &state.clipboard_unavailable {
            return Err(DeviceError::OperationFailed(reason.clone()));
        }
        state.clipboard = text.to_owned();
        state.events.push(FakeEvent::ClipboardSet(text.to_owned()));
        Ok(())
    }

    async fn copy_selection(&self, cut: bool) -> DeviceResult<Option<String>> {
        let mut state = self.state();
        state.events.push(FakeEvent::Copied { cut });
        let copied = state.selection.clone();
        if let Some(text) = &copied {
            state.clipboard = text.clone();
        }
        Ok(copied)
    }

    async fn paste_text(&self, text: &str, insert: bool) -> DeviceResult<()> {
        let mut state = self.state();
        state.pasteboard = Some(text.into());
        state.events.push(FakeEvent::Paste {
            text: text.into(),
            insert,
        });
        Ok(())
    }

    async fn pasteboard_text(&self) -> DeviceResult<Option<String>> {
        Ok(self.state().pasteboard.clone())
    }

    async fn list_emulator_snapshots(
        &self,
    ) -> DeviceResult<Vec<crate::snapshot::EmulatorSnapshot>> {
        self.state()
            .snapshots
            .clone()
            .ok_or_else(|| DeviceError::Unsupported("snapshots".into()))
    }

    async fn save_emulator_snapshot(
        &self,
        name: &str,
    ) -> DeviceResult<crate::snapshot::EmulatorSnapshot> {
        let mut state = self.state();
        let Some(snapshots) = state.snapshots.as_mut() else {
            return Err(DeviceError::Unsupported("snapshots".into()));
        };
        if snapshots.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
            return Err(DeviceError::OperationFailed(format!(
                "The emulator already has a snapshot named \u{201c}{name}\u{201d}."
            )));
        }
        let snapshot = crate::snapshot::EmulatorSnapshot {
            id: name.replace(' ', "_"),
            name: name.to_owned(),
            created_at: Some(1_700_000_000),
            size_bytes: Some(2_000_000_000),
            status: crate::snapshot::SnapshotStatus::Compatible,
        };
        snapshots.insert(0, snapshot.clone());
        state.events.push(FakeEvent::SnapshotSaved(name.to_owned()));
        Ok(snapshot)
    }

    async fn load_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        let mut state = self.state();
        let Some(snapshots) = state.snapshots.as_mut() else {
            return Err(DeviceError::Unsupported("snapshots".into()));
        };
        let Some(index) = snapshots
            .iter()
            .position(|s| s.name == name || s.id == name)
        else {
            return Err(DeviceError::OperationFailed(format!(
                "The emulator has no snapshot named \u{201c}{name}\u{201d}."
            )));
        };
        for (i, snapshot) in snapshots.iter_mut().enumerate() {
            if i == index {
                snapshot.status = crate::snapshot::SnapshotStatus::Loaded;
            } else if snapshot.status == crate::snapshot::SnapshotStatus::Loaded {
                snapshot.status = crate::snapshot::SnapshotStatus::Compatible;
            }
        }
        state
            .events
            .push(FakeEvent::SnapshotLoaded(name.to_owned()));
        Ok(())
    }

    async fn delete_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        let mut state = self.state();
        let Some(snapshots) = state.snapshots.as_mut() else {
            return Err(DeviceError::Unsupported("snapshots".into()));
        };
        let Some(index) = snapshots
            .iter()
            .position(|s| s.name == name || s.id == name)
        else {
            return Err(DeviceError::OperationFailed(format!(
                "The emulator has no snapshot named \u{201c}{name}\u{201d}."
            )));
        };
        snapshots.remove(index);
        state
            .events
            .push(FakeEvent::SnapshotDeleted(name.to_owned()));
        Ok(())
    }

    async fn set_camera_feed(
        &self,
        source: Option<&CameraSource>,
    ) -> DeviceResult<CameraFeedReport> {
        let mut state = self.state();
        if !state.camera_supported {
            return Err(DeviceError::Unsupported("the simulator camera".into()));
        }
        state.events.push(FakeEvent::CameraFeed(source.cloned()));
        let mac_camera_name = match source {
            Some(CameraSource::MacCamera(name)) => {
                Some(name.clone().unwrap_or_else(|| "FaceTime HD Camera".into()))
            }
            _ => None,
        };
        Ok(CameraFeedReport {
            width: 1080,
            height: 1920,
            mac_camera_name,
            ..CameraFeedReport::default()
        })
    }

    async fn launch_app_with_camera(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        let mut state = self.state();
        if !state.camera_supported {
            return Err(DeviceError::Unsupported("the simulator camera".into()));
        }
        if !state.apps.iter().any(|a| a.bundle_id == bundle_id) {
            return Err(DeviceError::OperationFailed(format!(
                "{bundle_id} is not installed."
            )));
        }
        state.launches.push((bundle_id.into(), options.clone()));
        state
            .events
            .push(FakeEvent::LaunchWithCamera(bundle_id.into()));
        state.foreground = Some(bundle_id.into());
        Ok(Some(4242))
    }

    async fn user_defaults(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        let state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported(
                "reading an app's preferences".into(),
            ));
        }
        let contents = fake_defaults_of(&state, bundle_id)?;
        match domain {
            None => Ok(contents.to_vec()),
            Some(name) => contents
                .iter()
                .find(|c| c.domain.name == name)
                .map(|c| vec![c.clone()])
                .ok_or_else(|| unknown_fake_domain(name, contents)),
        }
    }

    async fn set_user_default(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
        key: &str,
        value: &serde_json::Value,
    ) -> DeviceResult<()> {
        let mut state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported(
                "changing an app's preferences".into(),
            ));
        }
        fake_defaults_of(&state, bundle_id)?;
        let contents = state.user_defaults.get_mut(bundle_id).expect("checked");
        let index = fake_domain_index(contents, domain)?;
        let name = contents[index].domain.name.clone();
        contents[index]
            .entries
            .insert(key.to_owned(), value.clone());
        state.events.push(FakeEvent::UserDefaultSet(
            bundle_id.into(),
            name,
            key.into(),
            value.clone(),
        ));
        Ok(())
    }

    async fn remove_user_default(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
        key: &str,
    ) -> DeviceResult<bool> {
        let mut state = self.state();
        if !state.app_actions_supported {
            return Err(DeviceError::Unsupported(
                "changing an app's preferences".into(),
            ));
        }
        fake_defaults_of(&state, bundle_id)?;
        let contents = state.user_defaults.get_mut(bundle_id).expect("checked");
        let index = fake_domain_index(contents, domain)?;
        let name = contents[index].domain.name.clone();
        let existed = contents[index].entries.remove(key).is_some();
        if existed {
            state.events.push(FakeEvent::UserDefaultRemoved(
                bundle_id.into(),
                name,
                key.into(),
            ));
        }
        Ok(existed)
    }

    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        self.state()
            .locale
            .clone()
            .ok_or_else(|| DeviceError::Unsupported("reading the language".into()))
    }

    async fn set_locale(&self, locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        let mut state = self.state();
        if state.locale.is_none() {
            return Err(DeviceError::Unsupported("changing the language".into()));
        }
        state.locale = Some(locale.clone());
        state.events.push(FakeEvent::LocaleSet(locale.clone()));
        Ok(state.locale_change.clone())
    }

    async fn list_app_files(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Vec<AppFileEntry>> {
        let state = self.state();
        if !state.files_supported {
            return Err(DeviceError::Unsupported("listing an app's files".into()));
        }
        let files = state.files.get(&(bundle_id.to_owned(), container.clone()));
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let mut entries: Vec<AppFileEntry> = Vec::new();
        let mut folders: Vec<String> = Vec::new();
        for (key, file) in files.into_iter().flatten() {
            let Some(rest) = key.strip_prefix(&prefix) else {
                continue;
            };
            match rest.split_once('/') {
                Some((folder, _)) => {
                    if !folders.iter().any(|known| known == folder) {
                        folders.push(folder.to_owned());
                        entries.push(AppFileEntry {
                            name: folder.to_owned(),
                            kind: FileKind::Folder,
                            size: 0,
                            modified: Some(file.modified),
                        });
                    }
                }
                None => entries.push(fake_file_entry(rest, file)),
            }
        }
        if entries.is_empty() && !path.is_empty() {
            let is_file = files.is_some_and(|files| files.contains_key(path));
            return Err(DeviceError::OperationFailed(if is_file {
                format!("{path} is a file, not a folder.")
            } else {
                format!("There is no folder {path} in the container.")
            }));
        }
        Ok(entries)
    }

    async fn app_file_info(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        let state = self.state();
        if !state.files_supported {
            return Err(DeviceError::Unsupported("reading an app's files".into()));
        }
        let Some(files) = state.files.get(&(bundle_id.to_owned(), container.clone())) else {
            return Ok(None);
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        if let Some(file) = files.get(path) {
            return Ok(Some(fake_file_entry(name, file)));
        }
        let prefix = format!("{path}/");
        Ok(files
            .keys()
            .any(|key| key.starts_with(&prefix))
            .then(|| AppFileEntry {
                name: name.to_owned(),
                kind: FileKind::Folder,
                size: 0,
                modified: None,
            }))
    }

    async fn pull_app_file(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
        destination: &Path,
        limit: Option<u64>,
    ) -> DeviceResult<u64> {
        let data = {
            let state = self.state();
            if !state.files_supported {
                return Err(DeviceError::Unsupported("reading an app's files".into()));
            }
            if let Some(message) = &state.pull_failure {
                return Err(DeviceError::OperationFailed(message.clone()));
            }
            let file = state
                .files
                .get(&(bundle_id.to_owned(), container.clone()))
                .and_then(|files| files.get(path))
                .ok_or_else(|| DeviceError::OperationFailed(format!("There is no file {path}.")))?;
            if file.link {
                return Err(DeviceError::OperationFailed(format!(
                    "{path} is a link that leaves the app's container."
                )));
            }
            let end = limit.map_or(file.data.len(), |limit| file.data.len().min(limit as usize));
            file.data[..end].to_vec()
        };
        std::fs::write(destination, &data)
            .map_err(|error| DeviceError::OperationFailed(error.to_string()))?;
        Ok(data.len() as u64)
    }

    async fn add_media(&self, paths: &[String]) -> DeviceResult<()> {
        let mut sizes = Vec::new();
        for path in paths {
            let metadata = std::fs::metadata(path)
                .map_err(|error| DeviceError::OperationFailed(error.to_string()))?;
            sizes.push(metadata.len());
        }
        self.state().events.push(FakeEvent::MediaAdded(sizes));
        Ok(())
    }

    async fn push_app_file(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
        source: &Path,
    ) -> DeviceResult<()> {
        let data = std::fs::read(source)
            .map_err(|error| DeviceError::OperationFailed(error.to_string()))?;
        let mut state = self.state();
        if !state.files_supported {
            return Err(DeviceError::Unsupported("writing an app's files".into()));
        }
        let size = data.len() as u64;
        let files = state
            .files
            .entry((bundle_id.to_owned(), container.clone()))
            .or_default();
        if files.get(path).is_some_and(|file| file.link) {
            return Err(DeviceError::OperationFailed(format!(
                "{path} is a link that leaves the app's container."
            )));
        }
        files.insert(
            path.to_owned(),
            FakeFile {
                data,
                modified: 1_796_300_000,
                link: false,
            },
        );
        state.events.push(FakeEvent::AppFileWritten(
            bundle_id.into(),
            path.into(),
            size,
        ));
        Ok(())
    }

    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        let mut reports = self.state().reports.clone();
        reports.sort_by_key(|r| std::cmp::Reverse(r.date));
        Ok(reports)
    }

    async fn read_diagnostic_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        if !self.state().reports.iter().any(|r| r.id == id) {
            return Err(DeviceError::OperationFailed(format!(
                "There is no report named {id}."
            )));
        }
        Ok(self.state().report_data.clone())
    }

    async fn recent_logs(
        &self,
        filter: &LogFilter,
        _interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        // The fake ignores `interval`: its sample lines have fixed dates.
        let matching: Vec<LogEntry> = self
            .state()
            .logs
            .iter()
            .filter(|e| filter.matches(e))
            .cloned()
            .collect();
        let skip = matching.len().saturating_sub(limit as usize);
        Ok(matching.into_iter().skip(skip).collect())
    }
}

pub struct FakeBackend {
    id: String,
    devices: Mutex<Vec<DeviceDescriptor>>,
    sessions: Mutex<HashMap<String, Arc<FakeSession>>>,
    /// How installs go on a device that was shut down, for its next session.
    installs: Mutex<HashMap<String, (Duration, Option<DeviceError>)>>,
    /// Every simulator created: name, model and runtime as asked for.
    created: Mutex<Vec<(String, String, Option<String>)>>,
    /// The ids of the simulators created as temporary.
    created_temporary: Mutex<Vec<String>>,
    /// The ids of every device deleted.
    deleted: Mutex<Vec<String>>,
    /// The ids of every device started with a cold boot.
    cold_booted: Mutex<Vec<String>>,
    service_profiles: Mutex<HashMap<String, String>>,
    /// The ids of every device whose data was wiped.
    wiped: Mutex<Vec<String>>,
    /// Every start, stop and wipe asked for, in order: "shutdown A", "cold_boot A".
    power: Mutex<Vec<String>>,
    /// What `shutdown`, `boot` or `wipe` fails with, by that word.
    failing: Mutex<HashMap<&'static str, String>>,
    /// While set, a boot waits for a permit before the device counts as started.
    held_boots: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// The settings `configure_emulator` saved, by device id.
    configurations: Mutex<HashMap<String, EmulatorConfiguration>>,
    /// What the catalog says of Android: nothing (no SDK), or the SDK with or without images.
    android: Mutex<FakeAndroid>,
    /// The runtime images `simulator_runtimes` lists; `None` answers that it is unsupported.
    runtimes: Mutex<Option<Vec<SimulatorRuntimeCache>>>,
    /// The runtime ids `build_shared_cache` was asked to build, in order.
    built_caches: Mutex<Vec<String>>,
    /// What the backend says of how much runs; `None` is a backend that does not count it.
    pub capacity: Mutex<Option<serde_json::Value>>,
    /// The running devices it lists; `None` is a backend that cannot say who started them.
    pub running: Mutex<Option<Vec<RunningDevice>>>,
    /// The answers to `disk_shortage`, the last one again and again.
    pub disk_shortages: Mutex<Vec<Option<String>>>,
    /// How long opening a session takes.
    open_session_delay: Mutex<Duration>,
    /// Successful opens, including callers that later decline to take a screenshot.
    opened: Mutex<Vec<String>>,
}

/// The Android SDK a [`FakeBackend`]'s catalog pretends this Mac has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FakeAndroid {
    /// No SDK: the catalog says nothing about Android.
    #[default]
    NoSdk,
    /// An SDK without a system image this Mac runs.
    NoSystemImage,
    /// An SDK with two system images and two device profiles.
    SystemImages,
}

/// What the fake catalog says when the Android SDK has no system image.
pub const FAKE_NO_SYSTEM_IMAGE: &str = "No compatible Android system image is installed.";

/// The fake Android profiles: id, name, hardware.
pub const FAKE_ANDROID_PROFILES: [(&str, &str, &str); 2] = [
    ("pixel-9", "Pixel 9", "1080 × 2424, 420 dpi"),
    ("tablet", "Tablet", "1600 × 2560, 320 dpi"),
];

/// The fake Android system images: id, name, version.
pub const FAKE_ANDROID_IMAGES: [(&str, &str, &str); 2] = [
    (
        "system-images/android-36/google_apis/arm64-v8a/",
        "Android 16 (API 36) · Google APIs",
        "16",
    ),
    (
        "system-images/android-35/google_apis/arm64-v8a/",
        "Android 15 (API 35) · Google APIs",
        "15",
    ),
];

impl FakeBackend {
    /// Makes an AVD the way Tether does: its id is the name with every run of other characters
    /// turned into `_`, and an id that is taken is refused.
    fn create_fake_emulator(
        &self,
        name: &str,
        model: &str,
        os_version: Option<&str>,
    ) -> DeviceResult<DeviceDescriptor> {
        let mut id = String::new();
        for c in name.trim().chars() {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                id.push(c);
            } else if !id.ends_with('_') {
                id.push('_');
            }
        }
        let id = id.trim_matches(['_', '.']).to_owned();
        if !id.chars().any(|c| c.is_ascii_alphanumeric()) {
            return Err(DeviceError::OperationFailed(
                "An Android emulator's name needs at least one letter or digit.".into(),
            ));
        }
        let mut devices = self.devices.lock().unwrap();
        if devices.iter().any(|d| d.id.eq_ignore_ascii_case(&id)) {
            return Err(DeviceError::OperationFailed(format!(
                "An Android emulator with the AVD ID {id} already exists. Choose another name."
            )));
        }
        let image = FAKE_ANDROID_IMAGES
            .iter()
            .find(|(image, _, _)| os_version.is_none_or(|wanted| wanted == *image))
            .ok_or_else(|| {
                DeviceError::OperationFailed(format!(
                    "No installed system image {}.",
                    os_version.unwrap_or_default()
                ))
            })?;
        let profile = FAKE_ANDROID_PROFILES
            .iter()
            .find(|(id, profile, _)| model == *id || model.eq_ignore_ascii_case(profile))
            .expect("checked by the caller");
        self.created
            .lock()
            .unwrap()
            .push((name.into(), model.into(), os_version.map(Into::into)));
        let device = DeviceDescriptor {
            id,
            name: name.trim().into(),
            kind: DeviceKind::Emulator,
            platform: DevicePlatform::Android,
            os_version: image.2.into(),
            model_name: profile.1.into(),
            model_identifier: None,
            state: DeviceState::Shutdown,
            backend_id: self.id.clone(),
            simulator: Default::default(),
            unavailability_reason: None,
        };
        devices.push(device.clone());
        Ok(device)
    }

    pub fn new() -> Self {
        Self::with_devices("fake", sample_devices("fake"))
    }

    pub fn with_devices(id: &str, devices: Vec<DeviceDescriptor>) -> Self {
        Self {
            id: id.into(),
            devices: Mutex::new(devices),
            sessions: Mutex::new(HashMap::new()),
            installs: Mutex::new(HashMap::new()),
            created: Mutex::new(Vec::new()),
            created_temporary: Mutex::new(Vec::new()),
            deleted: Mutex::new(Vec::new()),
            cold_booted: Mutex::new(Vec::new()),
            service_profiles: Mutex::default(),
            wiped: Mutex::new(Vec::new()),
            power: Mutex::new(Vec::new()),
            failing: Mutex::new(HashMap::new()),
            held_boots: Mutex::new(None),
            configurations: Mutex::new(HashMap::new()),
            android: Mutex::new(FakeAndroid::NoSdk),
            runtimes: Mutex::new(None),
            built_caches: Mutex::new(Vec::new()),
            capacity: Mutex::default(),
            running: Mutex::default(),
            disk_shortages: Mutex::default(),
            open_session_delay: Mutex::new(Duration::ZERO),
            opened: Mutex::default(),
        }
    }

    /// Makes `simulator_runtimes` list these runtime images from now on.
    pub fn set_runtimes(&self, runtimes: Vec<SimulatorRuntimeCache>) {
        *self.runtimes.lock().unwrap() = Some(runtimes);
    }

    /// The runtime ids `build_shared_cache` built, in order.
    pub fn built_caches(&self) -> Vec<String> {
        self.built_caches.lock().unwrap().clone()
    }

    /// Sets what the host says of how the simulator `id` runs.
    pub fn set_simulator_details(&self, id: &str, details: SimulatorDetails) {
        if let Some(device) = self.devices.lock().unwrap().iter_mut().find(|d| d.id == id) {
            device.simulator = details;
        }
    }

    /// Makes the catalog list Android as `android` says, from now on.
    pub fn set_android(&self, android: FakeAndroid) {
        *self.android.lock().unwrap() = android;
    }

    /// The simulators created through this backend: name, model, runtime.
    pub fn created(&self) -> Vec<(String, String, Option<String>)> {
        self.created.lock().unwrap().clone()
    }

    /// The ids of the simulators created through this backend as temporary.
    pub fn created_temporary(&self) -> Vec<String> {
        self.created_temporary.lock().unwrap().clone()
    }

    /// The ids of the devices deleted through this backend.
    pub fn deleted(&self) -> Vec<String> {
        self.deleted.lock().unwrap().clone()
    }

    /// The ids of the devices whose data was wiped through this backend.
    pub fn wiped(&self) -> Vec<String> {
        self.wiped.lock().unwrap().clone()
    }

    /// The settings saved for `id` with `configure_emulator`, if any.
    pub fn configuration(&self, id: &str) -> Option<EmulatorConfiguration> {
        self.configurations.lock().unwrap().get(id).cloned()
    }

    /// The ids of the devices started with a cold boot through this backend.
    pub fn cold_booted(&self) -> Vec<String> {
        self.cold_booted.lock().unwrap().clone()
    }

    /// Every start, stop and wipe asked for, in order.
    pub fn power(&self) -> Vec<String> {
        self.power.lock().unwrap().clone()
    }

    /// Makes `operation` ("shutdown", "boot" or "wipe") fail with `message` from now on; a
    /// cold boot counts as a boot.
    pub fn fail_power(&self, operation: &'static str, message: &str) {
        self.failing
            .lock()
            .unwrap()
            .insert(operation, message.into());
    }

    /// Undoes every [`Self::fail_power`].
    pub fn stop_failing_power(&self) {
        self.failing.lock().unwrap().clear();
    }

    /// Keeps every boot from now on waiting until a permit is added to the returned semaphore.
    pub fn hold_boots(&self) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        *self.held_boots.lock().unwrap() = Some(gate.clone());
        gate
    }

    async fn start(&self, id: &str) -> DeviceResult<()> {
        self.refuse_if_failing("boot")?;
        let gate = self.held_boots.lock().unwrap().clone();
        if let Some(gate) = gate {
            let permit = gate
                .acquire()
                .await
                .map_err(|_| DeviceError::OperationFailed("The held boot was abandoned.".into()))?;
            permit.forget();
        }
        self.update(id, |d| {
            d.state = DeviceState::Booted;
            d.unavailability_reason = None;
        })
    }

    fn refuse_if_failing(&self, operation: &str) -> DeviceResult<()> {
        match self.failing.lock().unwrap().get(operation) {
            Some(message) => Err(DeviceError::OperationFailed(message.clone())),
            None => Ok(()),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The session handed out for `id`, opening it if needed.
    pub fn fake_session(&self, id: &str) -> Option<Arc<FakeSession>> {
        let device = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()?;
        let mut sessions = self.sessions.lock().unwrap();
        Some(
            sessions
                .entry(id.into())
                .or_insert_with(|| {
                    let session = Self::make_session(device);
                    if let Some((time, failure)) = self.installs.lock().unwrap().get(id).cloned() {
                        session.set_install_time(time);
                        session.set_install_failure(failure);
                    }
                    Arc::new(session)
                })
                .clone(),
        )
    }

    pub fn set_devices(&self, devices: Vec<DeviceDescriptor>) {
        *self.devices.lock().unwrap() = devices;
    }

    /// Makes opening a session take this long, as a phone that is slow to answer does.
    pub fn set_open_session_delay(&self, delay: Duration) {
        *self.open_session_delay.lock().unwrap() = delay;
    }

    pub fn opened_sessions(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }

    fn stopped_simulator<'a>(
        devices: &'a [DeviceDescriptor],
        id: &str,
    ) -> DeviceResult<&'a DeviceDescriptor> {
        let device = devices
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if device.kind != DeviceKind::Simulator
            || device.platform == DevicePlatform::Android
            || device.state != DeviceState::Shutdown
        {
            return Err(DeviceError::Unsupported(
                "cloning or erasing this device".into(),
            ));
        }
        Ok(device)
    }

    fn make_session(device: DeviceDescriptor) -> FakeSession {
        if device.platform == DevicePlatform::IpadOs {
            FakeSession::with_display(
                device,
                DisplayInfo {
                    pixel_width: 1640.0,
                    pixel_height: 2360.0,
                    scale: 2.0,
                },
            )
        } else {
            FakeSession::new(device)
        }
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut DeviceDescriptor)) -> DeviceResult<()> {
        let mut devices = self.devices.lock().unwrap();
        let device = devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        change(device);
        Ok(())
    }
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl DeviceBackend for FakeBackend {
    async fn capacity(&self) -> Option<serde_json::Value> {
        self.capacity.lock().unwrap().clone()
    }

    async fn running_devices(&self) -> Option<Vec<RunningDevice>> {
        self.running.lock().unwrap().clone()
    }

    /// Recorded as "stop A", or "stop A ending its use".
    async fn shutdown_started(
        &self,
        id: &str,
        registration: &str,
        use_id: Option<&str>,
    ) -> DeviceResult<()> {
        let mut running = self.running.lock().unwrap();
        let listed = running.get_or_insert_default();
        let Some(index) = listed
            .iter()
            .position(|d| d.id == id && d.registration.as_deref() == Some(registration))
        else {
            return Err(DeviceError::OperationFailed("it changed.".into()));
        };
        let device = listed.remove(index);
        if device.used_by.is_some() && (use_id.is_none() || device.use_id.as_deref() != use_id) {
            listed.insert(index, device);
            return Err(DeviceError::OperationFailed("somebody uses it.".into()));
        }
        let use_ended = if device.used_by.is_some() {
            " ending its use"
        } else {
            ""
        };
        self.power
            .lock()
            .unwrap()
            .push(format!("stop {id}{use_ended}"));
        Ok(())
    }

    async fn disk_shortage(&self) -> Option<String> {
        let mut answers = self.disk_shortages.lock().unwrap();
        if answers.len() > 1 {
            return answers.remove(0);
        }
        answers.first().cloned().flatten()
    }

    async fn devices(&self, _refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(self.devices.lock().unwrap().clone())
    }

    async fn boot(&self, id: &str) -> DeviceResult<()> {
        self.power.lock().unwrap().push(format!("boot {id}"));
        self.start(id).await
    }

    /// Recorded as "boot A" when it starts as it ran, "boot A slim" or "boot A full" otherwise;
    /// a slim choice is kept on the device, and a cache built while it ran is now in use.
    async fn boot_as(&self, id: &str, slim: Option<bool>, remember: bool) -> DeviceResult<()> {
        let mut entry = match slim {
            Some(true) => format!("boot {id} slim"),
            Some(false) => format!("boot {id} full"),
            None => format!("boot {id}"),
        };
        if remember {
            entry.push_str(" remembered");
        }
        self.power.lock().unwrap().push(entry);
        if let Some(device) = self.devices.lock().unwrap().iter_mut().find(|d| d.id == id) {
            if let Some(slim) = slim {
                device.simulator.is_slim = slim;
            }
            if device.simulator.shared_cache == Some(SharedCacheStatus::RestartNeeded) {
                device.simulator.shared_cache = Some(SharedCacheStatus::Present);
            }
        }
        self.start(id).await
    }

    async fn check_boot_as(&self, _: &str, _: Option<bool>) -> DeviceResult<()> {
        self.refuse_if_failing("check_boot_as")
    }

    async fn simulator_runtimes(&self) -> DeviceResult<Vec<SimulatorRuntimeCache>> {
        self.runtimes
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| DeviceError::Unsupported("simulator runtimes".into()))
    }

    /// Marks every image of the runtime present, and its running simulators restart-needed.
    async fn build_shared_cache(&self, runtime_id: &str) -> DeviceResult<SimulatorRuntimeCache> {
        self.refuse_if_failing("build_shared_cache")?;
        self.built_caches.lock().unwrap().push(runtime_id.into());
        let mut built = None;
        if let Some(runtimes) = self.runtimes.lock().unwrap().as_mut() {
            for runtime in runtimes.iter_mut().filter(|r| r.id == runtime_id) {
                runtime.status = Some(SharedCacheStatus::Present);
                built = Some(runtime.clone());
            }
        }
        for device in self.devices.lock().unwrap().iter_mut() {
            if device.simulator.runtime.as_deref() == Some(runtime_id) {
                device.simulator.shared_cache = Some(if device.is_booted() {
                    SharedCacheStatus::RestartNeeded
                } else {
                    SharedCacheStatus::Present
                });
            }
        }
        built.ok_or_else(|| {
            DeviceError::OperationFailed(format!(
                "No installed simulator runtime is called {runtime_id}."
            ))
        })
    }

    async fn services_match(&self, id: &str, profile: &str, running: bool) -> DeviceResult<bool> {
        Ok(running
            && self
                .service_profiles
                .lock()
                .unwrap()
                .get(id)
                .is_some_and(|active| active == profile))
    }

    async fn boot_with_services(&self, id: &str, profile: &str) -> DeviceResult<()> {
        self.boot(id).await?;
        self.service_profiles
            .lock()
            .unwrap()
            .insert(id.into(), profile.into());
        Ok(())
    }

    async fn cold_boot(&self, id: &str) -> DeviceResult<()> {
        self.power.lock().unwrap().push(format!("cold_boot {id}"));
        self.start(id).await?;
        self.cold_booted.lock().unwrap().push(id.into());
        Ok(())
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        self.power.lock().unwrap().push(format!("shutdown {id}"));
        self.refuse_if_failing("shutdown")?;
        self.service_profiles.lock().unwrap().remove(id);
        self.update(id, |d| {
            d.state = DeviceState::Shutdown;
            d.unavailability_reason = None;
        })?;
        if let Some(session) = self.sessions.lock().unwrap().remove(id) {
            let state = session.state();
            let how = (state.install_time, state.install_failure.clone());
            self.installs.lock().unwrap().insert(id.into(), how);
        }
        Ok(())
    }

    async fn create_simulator(
        &self,
        name: &str,
        model: &str,
        os_version: Option<&str>,
        temporary: bool,
    ) -> DeviceResult<DeviceDescriptor> {
        if *self.android.lock().unwrap() == FakeAndroid::SystemImages
            && FAKE_ANDROID_PROFILES
                .iter()
                .any(|(id, name, _)| model == *id || model.eq_ignore_ascii_case(name))
        {
            return self.create_fake_emulator(name, model, os_version);
        }
        if !model.starts_with("iPhone") && !model.starts_with("iPad") {
            return Err(DeviceError::OperationFailed(format!(
                "No device type is called \"{model}\"."
            )));
        }
        let mut created = self.created.lock().unwrap();
        created.push((name.into(), model.into(), os_version.map(Into::into)));
        let device = DeviceDescriptor {
            id: format!("FAKE-CREATED-{}", created.len()),
            name: name.into(),
            kind: DeviceKind::Simulator,
            platform: if model.starts_with("iPad") {
                DevicePlatform::IpadOs
            } else {
                DevicePlatform::Ios
            },
            os_version: os_version.unwrap_or("26.3").into(),
            model_name: model.into(),
            model_identifier: None,
            state: DeviceState::Shutdown,
            simulator: Default::default(),
            backend_id: self.id.clone(),
            unavailability_reason: None,
        };
        if temporary {
            self.created_temporary
                .lock()
                .unwrap()
                .push(device.id.clone());
        }
        self.devices.lock().unwrap().push(device.clone());
        Ok(device)
    }

    async fn rename_device(&self, id: &str, name: &str) -> DeviceResult<()> {
        let mut devices = self.devices.lock().unwrap();
        let device = devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        device.name = name.into();
        Ok(())
    }

    async fn clone_simulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        let mut devices = self.devices.lock().unwrap();
        let mut copy = Self::stopped_simulator(&devices, id)?.clone();
        copy.id = uuid::Uuid::new_v4().to_string();
        copy.name = name.into();
        devices.push(copy.clone());
        Ok(copy)
    }

    async fn erase_simulator(&self, id: &str) -> DeviceResult<()> {
        let devices = self.devices.lock().unwrap();
        Self::stopped_simulator(&devices, id)?;
        self.sessions.lock().unwrap().remove(id);
        self.wiped.lock().unwrap().push(id.into());
        Ok(())
    }

    async fn delete_device(&self, id: &str) -> DeviceResult<()> {
        let mut devices = self.devices.lock().unwrap();
        let before = devices.len();
        devices.retain(|d| d.id != id);
        if devices.len() == before {
            return Err(DeviceError::DeviceNotFound(id.into()));
        }
        self.sessions.lock().unwrap().remove(id);
        self.deleted.lock().unwrap().push(id.into());
        Ok(())
    }

    async fn wipe_device_data(&self, id: &str) -> DeviceResult<()> {
        let state = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.state)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if state != DeviceState::Shutdown {
            return Err(DeviceError::OperationFailed(format!(
                "{id} is running; shut it down first."
            )));
        }
        self.power.lock().unwrap().push(format!("wipe {id}"));
        self.refuse_if_failing("wipe")?;
        self.wiped.lock().unwrap().push(id.into());
        Ok(())
    }

    /// What `configure_emulator` last saved, or 2 GB, 4 cores, 6 GB of storage and quick boot.
    /// Anything but an emulator is refused.
    async fn emulator_configuration(&self, id: &str) -> DeviceResult<EmulatorConfiguration> {
        let device = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if device.kind != DeviceKind::Emulator {
            return Err(DeviceError::Unsupported("editing devices".into()));
        }
        Ok(self.configuration(id).unwrap_or(EmulatorConfiguration {
            name: device.name,
            memory_mb: 2048,
            cores: 4,
            storage_mb: 6144,
            boot: EmulatorBootOption::Quick,
        }))
    }

    /// Saves the settings and the name; a running emulator or a storage change is refused.
    async fn configure_emulator(
        &self,
        id: &str,
        configuration: &EmulatorConfiguration,
    ) -> DeviceResult<()> {
        let current = self.emulator_configuration(id).await?;
        let mut devices = self.devices.lock().unwrap();
        let device = devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if device.state != DeviceState::Shutdown {
            return Err(DeviceError::OperationFailed(format!(
                "{id} is running; shut it down first."
            )));
        }
        if configuration.storage_mb != current.storage_mb {
            return Err(DeviceError::OperationFailed(
                "An emulator's internal storage can't be changed.".into(),
            ));
        }
        device.name = configuration.name.clone();
        self.configurations
            .lock()
            .unwrap()
            .insert(id.into(), configuration.clone());
        Ok(())
    }

    /// Adds a shut-down copy whose id is the name with spaces as `_`; a running emulator and a
    /// taken id (ignoring case) are refused.
    async fn duplicate_emulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        let mut devices = self.devices.lock().unwrap();
        let source = devices
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if source.kind != DeviceKind::Emulator {
            return Err(DeviceError::Unsupported("duplicating devices".into()));
        }
        if source.state != DeviceState::Shutdown {
            return Err(DeviceError::OperationFailed(format!(
                "{id} is running; shut it down first."
            )));
        }
        let copy_id = name.replace(' ', "_");
        if devices.iter().any(|d| d.id.eq_ignore_ascii_case(&copy_id)) {
            return Err(DeviceError::OperationFailed(format!(
                "An Android emulator with the AVD ID {copy_id} already exists."
            )));
        }
        let copy = DeviceDescriptor {
            id: copy_id,
            name: name.into(),
            ..source
        };
        devices.push(copy.clone());
        Ok(copy)
    }

    /// Two iPhones and an iPad on iOS 27.0 and 26.3; the older iPhone also runs 26.3. With
    /// [`FakeAndroid`] set, two Android profiles and images, or the reason there are none.
    async fn simulator_catalog(&self) -> DeviceResult<SimulatorCatalog> {
        let runtime = |version: &str| SimulatorRuntime {
            id: format!(
                "com.apple.CoreSimulator.SimRuntime.iOS-{}",
                version.replace('.', "-")
            ),
            name: format!("iOS {version}"),
            platform: DevicePlatform::Ios,
            version: version.into(),
        };
        let model = |name: &str, platform: DevicePlatform, versions: &[&str]| SimulatorModel {
            id: format!(
                "com.apple.CoreSimulator.SimDeviceType.{}",
                name.replace(' ', "-")
            ),
            name: name.into(),
            platform,
            hardware: None,
            runtime_ids: versions.iter().map(|v| runtime(v).id).collect(),
        };
        let mut catalog = SimulatorCatalog {
            models: vec![
                model("iPhone 18 Pro", DevicePlatform::Ios, &["27.0"]),
                model("iPhone 17", DevicePlatform::Ios, &["27.0", "26.3"]),
                model("iPad Pro 13-inch (M5)", DevicePlatform::IpadOs, &["27.0"]),
            ],
            runtimes: vec![runtime("27.0"), runtime("26.3")],
            unavailable: Vec::new(),
        };
        match *self.android.lock().unwrap() {
            FakeAndroid::NoSdk => {}
            FakeAndroid::NoSystemImage => catalog.unavailable.push(UnavailablePlatform {
                platform: DevicePlatform::Android,
                reason: FAKE_NO_SYSTEM_IMAGE.into(),
            }),
            FakeAndroid::SystemImages => {
                let images: Vec<SimulatorRuntime> = FAKE_ANDROID_IMAGES
                    .iter()
                    .map(|(id, name, version)| SimulatorRuntime {
                        id: (*id).into(),
                        name: (*name).into(),
                        platform: DevicePlatform::Android,
                        version: (*version).into(),
                    })
                    .collect();
                for (id, name, hardware) in FAKE_ANDROID_PROFILES {
                    catalog.models.push(SimulatorModel {
                        id: id.into(),
                        name: name.into(),
                        platform: DevicePlatform::Android,
                        hardware: Some(hardware.into()),
                        runtime_ids: images.iter().map(|image| image.id.clone()).collect(),
                    });
                }
                catalog.runtimes.extend(images);
            }
        }
        Ok(catalog)
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        let delay = *self.open_session_delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let device = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if !device.is_booted() {
            return Err(DeviceError::NotBooted(device.name));
        }
        let session = self.fake_session(id).expect("device exists");
        self.opened.lock().unwrap().push(id.into());
        Ok(session)
    }

    async fn device_registration(&self, id: &str) -> DeviceResult<Option<String>> {
        self.fake_session(id)
            .map(|session| Some(session.review_registration()))
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))
    }

    async fn review_check(
        &self,
        id: &str,
        registration: &str,
    ) -> Option<crate::device::ReviewCheck> {
        let session = self.fake_session(id)?;
        let token = session.review_registration();
        if registration != token {
            return None;
        }
        Some(Arc::new(move || session.review_registration() == token))
    }

    async fn open_registered_session(
        &self,
        id: &str,
        registration: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        let check = self
            .review_check(id, registration)
            .await
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        let session = self.open_session(id).await?;
        if !check() || self.device_registration(id).await?.as_deref() != Some(registration) {
            return Err(DeviceError::DeviceNotFound(id.into()));
        }
        Ok(session)
    }

    async fn open_emulator_session(
        &self,
        id: &str,
        generation: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        let session = self
            .fake_session(id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if session.device().kind != DeviceKind::Emulator
            || session.emulator_generation().as_deref() != Some(generation)
        {
            return Err(DeviceError::DeviceNotFound(id.into()));
        }
        self.open_session(id).await
    }
}
